//! The session against a stand-in helper (a shell script that speaks the helper's NDJSON): no microphone, no network, no model.
use super::*;
use crate::{hub::{Cfg, Out}, presenter::Canned};
use crate::plat::fs::PermissionsExt;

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
  case "$*" in *--always*)
    echo "$*" >> "$here/always-args"
    echo '{"event":"ready","recorder":"pw-record","device":"m","label":"Desk mic"}'; echo '{"event":"loaded","ms":5,"resident":true}'
    echo '{"event":"turn","item":"l0","p":0.2,"ms":30}'; echo '{"event":"done","item":"l0","text":"","words":[["Um.",0,20,90]]}'
    echo '{"event":"turn","item":"l1","p":0.95,"ms":30}'; echo '{"event":"done","item":"l1","text":"","words":[["Ship",100,120,99],["it",120,130,99],["today.",130,160,99]]}'
    cat > /dev/null; echo '{"event":"stopping"}'; echo '{"event":"end"}'; exit 0;;
  esac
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
    let f = d.join("backplane-voice"); std::fs::write(&f, HELPER).unwrap(); std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Another test's fork while the script was open for writing keeps it open in that child until its exec, and an exec meanwhile fails
    // "Text file busy". Wait until one exec works: no writer is left after that, so no later exec can fail so.
    for _ in 0..1000 {
        match crate::proc::std_cmd(crate::proc::Kind::Local, &f).arg("probe").output() {
            Err(e) if e.raw_os_error() == Some(crate::plat::errno::ETXTBSY) => std::thread::sleep(std::time::Duration::from_millis(5)),
            r => { r.expect("the stand-in helper runs"); break }
        }
    }
    std::env::set_var("BACKPLANE_VOICE_BIN", &f); d
}
/// The tests share `BACKPLANE_VOICE_BIN`: one at a time.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
struct Rig { hub: Arc<Hub>, v: Arc<Voice>, out: crate::hub::Outbox, bin: PathBuf, home: crate::plat::tmp::TempDir }
async fn rig(tag: &str) -> Rig {
    let home = crate::plat::tmp::short_dir(&format!("v-{tag}"));
    let bin = setup_bin(&home);
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let out = hub.attach(1); let v = start(&hub);
    Rig { hub, v, out, bin, home }
}
impl Rig {
    async fn rpc(&self, p: Value) -> Value { let h = self.hub.rpc_for("bots.voice").unwrap(); h.call(&self.hub, &Caller { gen: "1".into(), client: 1 }, &json!(7), "bots.voice", &p).await.remove(0) }
    fn key(&self) { std::fs::create_dir_all(self.home.join("secrets")).unwrap(); std::fs::write(key_path(&self.home), "sk-abcdefghijklmnopqrstuvwxyz\n").unwrap(); }
    /// Frames until `done` says so, at most 10 s.
    async fn until(&mut self, mut done: impl FnMut(&Value) -> bool) -> Vec<Value> {
        let mut all = vec![];
        loop {
            let o = tokio::time::timeout(Duration::from_secs(10), self.out.recv()).await.unwrap_or_else(|_| panic!("no end: {all:?}"));
            if let Some(Out::Value(v)) = o { if v["t"] == "voice" { let stop = done(&v); all.push(v); if stop { return all } } }
        }
    }
}
fn off(v: &Value) -> bool { v["ev"] == "view" && v["view"]["on"] == false }
fn replay(fs: &[Value], draft: &str) -> String {
    let (mut t, mut m) = (draft.to_string(), words::len(draft));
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
    // the person stopped: sound still on its way is waited for as long as it keeps coming, past the 3 s
    r.rpc(json!({"op":"stop"})).await;
    for (i, b) in [b"ij", b"kl"].iter().enumerate() { tokio::time::sleep(Duration::from_secs(2)).await; assert_eq!(upload(&r, &format!("{p}&at={}", 8 + 2 * i), *b).await.0, "200 OK"); }
    assert_eq!(upload(&r, &format!("{p}&at=12&end=1"), b"m").await, ok(13));
    let late = upload(&r, &format!("{p}&at=13"), b"never heard").await.0; assert!(late.starts_with("409") || late.starts_with("404"), "{late}");
    r.until(off).await; assert_eq!(std::fs::read(r.bin.join("audio")).unwrap(), b"abcdefghijklm");
    for _ in 0..50 { if r.v.st.lock().unwrap().live.is_none() { break } tokio::time::sleep(Duration::from_millis(20)).await }
    assert_eq!(upload(&r, &format!("{p}&at=12&end=1"), b"m").await, ok(13), "the answer to the last request was lost: all of it did arrive");
    assert_eq!(upload(&r, &format!("{p}&at=13"), b"n").await, ("404 Not Found".into(), "no such session 13".into()));
    assert_eq!(upload(&r, &p, b"n").await, ("404 Not Found".into(), "no such session".into()));
}
#[tokio::test(flavor = "multi_thread")] async fn a_client_that_goes_away_stops_the_microphone() {
    let _g = ONE.lock().await; let mut r = rig("gone").await; r.key();
    r.rpc(json!({"op":"start","thread":"t1","draft":"","src":"hub"})).await; r.until(|v| v["ev"] == "edit").await;
    r.hub.detach(1);
    for _ in 0..100 { if r.v.st.lock().unwrap().live.is_none() { return } tokio::time::sleep(Duration::from_millis(100)).await }
    panic!("the session outlived its client");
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
    for _ in 0..100 { if up(&r) { break } tokio::time::sleep(Duration::from_millis(50)).await }
    assert!(up(&r), "{}", r.hub.info_now());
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
    for _ in 0..100 {
        if std::fs::read_to_string(r.bin.join("serve-spawns")).unwrap_or_default().lines().count() >= 2 { break }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let spawns = std::fs::read_to_string(r.bin.join("serve-spawns")).unwrap_or_default();
    assert_eq!(spawns.lines().count(), 2, "model switch spawns the new model server");
    assert!(std::fs::read_to_string(r.bin.join("serve-args")).unwrap().contains("--model parakeet-v3"));
}

