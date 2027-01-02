//! Dictation's IO on the hub: `bots.voice`, `/voice/in`, the OpenAI key, the helper. The helper (`backplane-voice`, native/voice) is a child process: it holds the microphone,
//! the engines and the downloads, so nothing of them loads in the hub and a crash there ends one session. One live session at a time; its messages go to the client that
//! started it: `{"t":"voice","thread","ev":"view","view"}` (what to draw), `"level"`, `"edit"` (place::Edit), `"draft"` (a chip changed the words already there).
//!
//! The key is a secret (`<home>/secrets/openai.key`, 0600): the helper reads the file, so it is never in an argv, an environment, the log or a message.
use super::{dictation::{Dictation, Out, Reader}, page::{self, Prefs}, resident, vdict::{self, VDict}, words};
use crate::{api::{Body, Caller, Fut, HttpHandler, HttpReply, RpcHandler}, auth::Req, hub::{now_ms, Hub}, net::{botnet, pairing}, proc::{self, Kind}};
use bp_plat::{ask::Ask, pause::Machine};
use serde_json::{json, Value};
use std::{collections::HashMap, path::{Path, PathBuf}, process::Stdio, sync::{Arc, Mutex}, time::{Duration, Instant}};
use tokio::{io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader}, sync::mpsc};

const COPY_NO: &str = "a hub on a copied log (BACKPLANE_COPY=1) starts no dictation";
const NO_HELPER: &str = "backplane-voice did not start (is it installed next to Backplane?)";
const SET_UP: &str = "set up dictation in Settings, Voice: download the local model or add an OpenAI API key";
/// After its stop a client's sound may still be on its way: stdin closes once none has come for this long (a client that sends again what broke, `at`, may be silent longer) ...
const UPLOAD_GRACE: Duration = Duration::from_secs(3);
/// ... and this long after the stop whatever still comes: a client that goes on recording is not listened to. A client with `at` has at most 1 s of sound left when it says stop.
/// One without `at` that was stopped elsewhere may not know it and go on recording: its sound closes `UPLOAD_GRACE` after the stop, whatever still comes.
/// One without that stopped itself sends all that waits after it, 200 ms a request: 15 s of speech over an encrypted line with a 120 ms round trip are in 12.7 s after the end.
const STOP_HARD: Duration = Duration::from_secs(15);
/// A helper told to stop has this long to finish its last words.
const STOP_LIMIT: Duration = Duration::from_secs(20);
/// A new start may take the place of a client that records and is not heard any more: no sound came from it for this long. The same paired device over another connection
/// (its old one broke, and the hub has not heard of that): it is the same person. Not at once: two tabs of one browser are one device too.
const SILENT_SAME: Duration = Duration::from_secs(2);
/// Any other device: longer than a client that still records can be silent. A request may stand still for 30 s, and so may the next, before the client gives up (`WAIT`, `DEAF` in the window's voice_up.rs).
const SILENT_OTHER: Duration = Duration::from_secs(65);
/// How long a start waits for `SILENT_SAME` at most (a client that begins new requests until then keeps its place), and then for the old helper to be gone: 4 s together. The phones give up on a start after 8 s.
const HOLD: Duration = Duration::from_secs(3);
const CUT: Duration = Duration::from_secs(1);
/// A client whose session was cut off ends its recorder and may say stop by itself: its first stop within this time is that one, any other is a person's.
const OWN_STOP: Duration = Duration::from_secs(10);
const BUSY: &str = "already listening: stop the other dictation first";
const PIECE_MAX: u64 = 4 << 20;
/// Always-on was turned on with this hub's microphone: it opens after the first look, not before.
const NOT_LOOKED: &str = "it is not known yet what to pause for";

pub fn key_path(home: &Path) -> PathBuf { home.join("secrets/openai.key") }
fn dir(home: &Path) -> PathBuf { home.join("voice") }
fn local_dir(home: &Path) -> PathBuf { home.join("voice/local") }
/// Terms older hubs kept; read as more entries, never written.
fn dict_txt(home: &Path) -> PathBuf { home.join("voice/dictionary.txt") }
fn keywords_path(home: &Path) -> PathBuf { home.join("voice/keywords.txt") }
fn text_of(p: &Path) -> String { std::fs::read_to_string(p).unwrap_or_default() }
fn s<'a>(p: &'a Value, k: &str) -> &'a str { p.get(k).and_then(Value::as_str).unwrap_or("") }

/// Where the helper is: `BACKPLANE_VOICE_BIN`, else beside this program.
pub fn exe(_home: &Path) -> Option<PathBuf> {
    #[cfg(test)] { let f = _home.join("helper/backplane-voice"); if f.is_file() { return Some(f) } }
    if let Some(p) = std::env::var_os("BACKPLANE_VOICE_BIN").filter(|p| !p.is_empty()) { return Some(p.into()) }
    crate::plat::helper("backplane-voice")
}
/// The model is downloaded whole (the helper writes ready-<model> last).
pub fn ready(home: &Path, model: &str) -> bool { text_of(&local_dir(home).join(format!("ready-{}", vdict::model_id(model)))).trim() == "ok" }
/// The engine a setting (voice.engine: auto, local, cloud) picks: local when asked for, or for auto when the model is downloaded; else the cloud.
pub fn engine_of(want: &str, ready: bool) -> &'static str { if ready { if want == "cloud" { "openai" } else { "local" } } else if want == "local" { "local" } else { "openai" } }

/// The `voice.*` settings.
pub async fn prefs(hub: &Hub) -> Prefs {
    hub.settings_with_prefix("voice.").await.into_iter().filter(|(_, v)| !v.is_empty()).collect()
}
// While listening, only this switch is needed. Do not rebuild the dictionary settings each second.
async fn auto_send_now(hub: &Hub) -> bool { hub.setting(super::AUTO_SEND).await.as_deref() != Some("off") }
/// The dictionary as it stands: the entries, the learned fixes, and dictionary.txt's terms.
pub fn dict_of(p: &Prefs, home: &Path) -> VDict {
    let lines: Vec<&str> = p.iter().filter(|(k, _)| k.starts_with(vdict::E_PRE)).map(|(_, v)| v.as_str()).collect();
    let learned: Vec<(&str, &str)> = p.iter().filter_map(|(k, v)| k.strip_prefix(vdict::L_PRE).map(|h| (h, v.as_str()))).collect();
    let mut d = VDict::of(&lines, &learned); d.add_lines(&words::dict_parse(&text_of(&dict_txt(home)))); d
}
fn write_keywords(home: &Path, d: &VDict) { botnet::mkdir(&dir(home)); let _ = std::fs::write(keywords_path(home), words::keywords(d.terms()).join("\n")); }
fn live_args(home: &Path, engine: &str, model: &str, upload: bool, device: &str, server: &str) -> Vec<String> {
    let p = |x: PathBuf| x.to_string_lossy().into_owned();
    let mut a: Vec<String> = if engine == "local" { vec!["live".into(), "--engine".into(), "local".into(), "--local-dir".into(), p(local_dir(home)), "--model".into(), vdict::model_id(model).into()] }
        else { vec!["live".into(), "--key-file".into(), p(key_path(home)), "--keywords-file".into(), p(keywords_path(home))] };
    if upload { a.extend(["--source", "stdin", "--rate", "16000"].map(String::from)) } else if !device.is_empty() { a.extend(["--device".to_string(), device.to_string()]) }
    if engine == "local" && !server.is_empty() { a.extend(["--server".to_string(), server.to_string()]) }
    a
}
/// Whether always-on is wanted and runs, and what pauses it: a window on another machine looks at its own (`voice_pause.rs` there).
fn always_frame(p: &Prefs, want: bool, running: bool) -> Value { let c = super::always::Cfg::of(p); frame("", "always", json!({"want": want, "running": running, "pause": {"lock": c.pause_lock, "call": c.pause_call, "away": c.pause_away, "ignore": c.ignore}})) }
fn frame(thread: &str, ev: &str, mut body: Value) -> Value { body["t"] = json!("voice"); body["thread"] = json!(thread); body["ev"] = json!(ev); body }

// Match the resident recognizer's maximum input of 120 seconds at 16 kHz, signed 16-bit PCM.
const BROWSER_AUDIO_BYTES: usize = 120 * 16_000 * 2;

fn browser_audio_total(accepted: usize, chunk: usize) -> Result<usize, &'static str> {
    accepted.checked_add(chunk).filter(|total| *total <= BROWSER_AUDIO_BYTES)
        .ok_or("413 Payload Too Large")
}

#[test]
fn browser_audio_session_ceiling() {
    assert_eq!(browser_audio_total(BROWSER_AUDIO_BYTES - 2, 2), Ok(BROWSER_AUDIO_BYTES));
    assert_eq!(browser_audio_total(BROWSER_AUDIO_BYTES, 0), Ok(BROWSER_AUDIO_BYTES));
    assert_eq!(browser_audio_total(BROWSER_AUDIO_BYTES, 1), Err("413 Payload Too Large"));
}

/// Active dictation and its client audio channel.
struct Live { browser_owner: Option<String>, chunk_window: Instant, chunks: u32, accepted_bytes: usize, always: bool, id: u64, client: u64, thread: String, key: String, upload: bool, audio: Option<mpsc::Sender<Vec<u8>>>, got: Arc<Mutex<Got>>, /** when the first stop came */ asked: Option<Instant>, stopped: Option<Instant>, ctl: mpsc::UnboundedSender<Ctl> }
/// How much of an upload the helper was given, when the last of it came, and whether the client says where each request's sound begins.
struct Got { bytes: u64, /** when the last byte came, also of a piece sent again */ at: Instant, /** when the first byte of the last request came */ began: Instant, resumes: bool }
/// To a live session's reader: a client's send while dictating (cut, seq), Keep talking in an end-of-turn countdown, Jev's answer about a pause.
enum Ctl { Cut(u64, u64), Hold, AutoSend, Jev(u64, Option<f64>), /** always on: the open thread changed (between messages only) */ Target(String), /** another start took its place: end now, and say so */ End(tokio::sync::oneshot::Sender<()>) }
/// Always-on (always.rs): who turned it on and how to start it again; why it is paused ("" listening); muted by the person; the window's focus.
struct Always { client: u64, params: Value, /** the draft and the caret of the start that waits for the first look: that one start only */ typed: Option<(Value, Value)>, paused: String, off: bool, focused: bool, watching: bool }
#[derive(Default)]
struct St { /** the client whose start is on its way (one at a time), and whether it said stop meanwhile */ starting: Option<(u64, bool)>, /** clients whose session was cut off, and when: the stop they send by themselves is still to come (`OWN_STOP`) */ cut: HashMap<u64, Instant>, always: Option<Always>, live: Option<Live>, /** the last upload's key and count, once its session is over */ past: Option<(String, Arc<Mutex<Got>>)>, dicts: HashMap<String, Dictation>, job: bool, next: u64, /** when each thread's last end-of-turn send went */ auto: HashMap<String, Instant> }
/// The time that stops and uploads go by. A test may hold it (`tests::Hand`) and move it itself, so that what it finds does not depend on how fast the machine is.
#[derive(Default)]
struct Clock { #[cfg(test)] hand: std::sync::OnceLock<tests::Hand> }
impl Clock {
    fn now(&self) -> Instant { #[cfg(test)] if let Some(h) = self.hand.get() { return h.now() } Instant::now() }
    async fn until(&self, t: Instant) { #[cfg(test)] if let Some(h) = self.hand.get() { return h.until(t).await } tokio::time::sleep_until(t.into()).await }
}
#[derive(Default)]
pub struct Voice { st: Mutex<St>, clock: Clock, /** look now, not in 2 s */ wake: tokio::sync::Notify, /** a session is over */ freed: tokio::sync::Notify, #[cfg(test)] seen: std::sync::OnceLock<Mutex<Shown>>, /** the looks acted on */ #[cfg(test)] looks: std::sync::atomic::AtomicU64 }
/// Who else uses the microphone, and whether the screen is locked.
type Shown = (Ask<Vec<String>>, Ask<bool>);

/// The one start under way; dropped, the next may come.
struct Turn<'a>(&'a Voice);
impl Drop for Turn<'_> { fn drop(&mut self) { self.0.st.lock().unwrap().starting = None } }

impl Voice {
    /// The turn to start a session. Err(true): another client is still heard, or is starting; Err(false): nobody waits for it any more. A client that records and is not heard any more is cut off for it (`SILENT_SAME`, `SILENT_OTHER`).
    async fn turn(&self, hub: &Arc<Hub>, client: u64) -> Result<Turn<'_>, bool> {
        { let mut g = self.st.lock().unwrap(); if g.starting.is_some() { return Err(true) } g.starting = Some((client, false)); }
        let (turn, asked) = (Turn(self), self.clock.now()); let last = asked + HOLD; let reg = crate::net::start::registry(&hub.cfg.home); let device = |c| reg.as_ref().and_then(|r| r.device_of(c));
        loop {
            let freed = self.freed.notified(); tokio::pin!(freed); freed.as_mut().enable();
            let (due, old) = {
                let mut g = self.st.lock().unwrap(); let Some(l) = g.live.as_ref() else { return Ok(turn) };
                if !l.upload || l.asked.is_some() || l.stopped.is_some() || l.client == client { return Err(true) }
                let same = device(client).is_some_and(|d| device(l.client) == Some(d)); let (at, began) = { let g = l.got.lock().unwrap(); (g.at, g.began) };
                // bytes still come, but of no request begun since the start: the rest of what a client sent before it was gone holds the place no longer than `HOLD`
                let due = at + if same { SILENT_SAME } else { SILENT_OTHER }; let due = if same && began < asked { due.min(last) } else { due };
                if self.clock.now() < due { if !same || due > last { return Err(true) } (due, None) } else {
                    let l = g.live.take().unwrap(); g.past = Some((l.key.clone(), l.got.clone())); g.cut.retain(|c, _| hub.is_attached(*c)); g.cut.insert(l.client, self.clock.now());
                    // always-on was that client's: it does not start again there
                    if let Some(a) = g.always.as_mut().filter(|_| l.always) { a.off = true; a.paused.clear() } (due, Some(l)) }
            };
            let taken = old.is_some(); if let Some(l) = old { self.cut(hub, l).await } else { tokio::select! { _ = self.clock.until(due) => {} _ = &mut freed => {} } }
            if !hub.is_attached(client) || self.st.lock().unwrap().starting.is_some_and(|s| s.1) { return Err(false) }
            if taken { return Ok(turn) }
        }
    }
    /// The end of a session whose place a new start takes: its last words would go to a connection nobody reads, so they are not waited for.
    async fn cut(&self, hub: &Hub, l: Live) {
        let (tx, gone) = tokio::sync::oneshot::channel(); let _ = l.ctl.send(Ctl::End(tx));
        self.with(&l.thread, |d| { d.idle(); if l.always { d.always = false; d.paused.clear() } });
        hub.push(l.client, frame(&l.thread, "stop", json!({}))); self.tell(hub, l.client, &l.thread); drop(l);
        let _ = tokio::time::timeout(CUT, gone).await;
    }
    fn with<T>(&self, thread: &str, f: impl FnOnce(&mut Dictation) -> T) -> T { let mut g = self.st.lock().unwrap(); if g.dicts.len() > 64 { let keep = g.live.as_ref().map(|l| l.thread.clone()); g.dicts.retain(|k, _| Some(k) == keep.as_ref()); } f(g.dicts.entry(thread.to_string()).or_default()) }
    fn view(&self, thread: &str) -> Value { self.with(thread, |d| d.view()) }
    fn tell(&self, hub: &Hub, client: u64, thread: &str) { hub.push(client, frame(thread, "view", json!({"view": self.view(thread)}))); }
    fn fail(&self, hub: &Hub, client: u64, thread: &str, why: &str) -> Value { self.with(thread, |d| { d.idle(); d.err = why.to_string(); }); self.tell(hub, client, thread); json!({"path": ""}) }
    /// A start refused because another one listens: the client that asked is told, and the session that runs keeps its state, also in the same thread.
    fn busy(&self, hub: &Hub, client: u64, thread: &str) -> Value {
        let live = self.st.lock().unwrap().live.as_ref().map(|l| (l.client, l.thread == thread));
        if let Some((_, false)) = live { return self.fail(hub, client, thread, BUSY) }
        let mut d = self.with(thread, |d| d.clone()); if live.is_none_or(|l| l.0 != client) { d.idle() } d.err = BUSY.into();
        hub.push(client, frame(thread, "view", json!({"view": d.view()}))); json!({"path": ""})
    }
    /// Closes the helper's stdin: for a microphone session that is the stop, for an upload the end of the audio.
    fn close_audio(&self, id: u64) { let mut g = self.st.lock().unwrap(); if let Some(l) = g.live.as_mut().filter(|l| l.id == id) { l.audio = None; l.stopped.get_or_insert_with(|| self.clock.now()); } }

    async fn start(self: &Arc<Self>, hub: &Arc<Hub>, client: u64, p: &Value) -> Value {
        let (home, mut thread, upload) = (hub.cfg.home.clone(), s(p, "thread").to_string(), s(p, "src") == "client");
        let always = p["always"] == true;
        if always {
            // no thread open: Bub's chat
            if thread.is_empty() { thread = bub_thread(hub).await.unwrap_or_default() }
            if thread.is_empty() { return json!({"path": "", "error": "no thread to dictate into: open one, or set up Bub"}) }
        }
        let turn = self.turn(hub, client).await;
        // refused, nothing changes: always-on stays whose it is. Only for the client's own dictation it is noted, and starts after that
        // the hub's own start of always-on (`again`) found that a session runs already: nobody asked, so nobody is told, and a client does not take that for the end of its new session
        if matches!(turn, Err(false)) || turn.is_err() && p["looked"] == true { return json!({"path": ""}) }
        if turn.is_err() && !(always && self.st.lock().unwrap().live.as_ref().is_some_and(|l| l.client == client && !l.always)) { return self.busy(hub, client, &thread) }
        // always-on with the hub's microphone starts after the first look (`again`), which may come at once: this start gives its turn back before that
        let first = always && !upload && p["looked"] != true; let refused = turn.is_err(); let _turn = turn.ok().filter(|_| !first);
        if always {
            let watch = { let mut g = self.st.lock().unwrap(); let a = g.always.get_or_insert_with(|| Always { client, params: Value::Null, typed: None, paused: String::new(), off: false, focused: true, watching: false });
                a.client = client; a.params = json!({"thread": thread, "always": true, "src": s(p, "src"), "looked": true}); a.off = false; a.typed = first.then(|| (p["draft"].clone(), p["caret"].clone())); if first { a.paused = NOT_LOOKED.into() } !std::mem::replace(&mut a.watching, true) };
            if watch { let (v, h) = (self.clone(), hub.clone()); let w: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> = Box::pin(async move { v.watch(h).await }); tokio::spawn(w); }
            if upload { blind(hub, s(p, "blind")).await }
            if first { self.wake.notify_one(); return if refused { self.busy(hub, client, &thread) } else { json!({"path": ""}) } }
            if !self.st.lock().unwrap().always.as_ref().map_or(true, |a| a.paused.is_empty()) { self.tell(hub, client, &thread); return json!({"path": ""}) }
        }
        let draft = s(p, "draft"); let caret = p["caret"].as_u64().map_or(words::len(draft), |c| c as usize);
        if refused { return self.busy(hub, client, &thread) }
        self.with(&thread, |d| d.err.clear());
        if crate::copy::on() { return self.fail(hub, client, &thread, COPY_NO) }
        let pr = prefs(hub).await; let model = pr.get("voice.model").cloned().unwrap_or_default();
        let engine = engine_of(pr.get("voice.engine").map_or("auto", String::as_str), ready(&home, &model));
        if engine == "openai" && text_of(&key_path(&home)).trim().is_empty() { return self.fail(hub, client, &thread, SET_UP) }
        let Some(bin) = exe(&home) else { return self.fail(hub, client, &thread, NO_HELPER) };
        let d = dict_of(&pr, &home); write_keywords(&home, &d);
        let device = if upload { String::new() } else { pr.get("voice.device").cloned().unwrap_or_default() };
        // the resident recognizer, when it is up: the session starts with the model already loaded
        let (server, hold) = if engine == "local" { resident::of(&home).and_then(|r| r.server(&home, &model)).map_or((String::new(), None), |(p, h)| (p, Some(h))) } else { (String::new(), None) };
        let mut cmd = proc::tokio_cmd(if engine == "local" { Kind::Local } else { Kind::Net }, &bin);
        let mut args = live_args(&home, engine, &model, upload, &device, &server); if always { args.push("--always".into()) }
        // the speaker check (off unless turned on): only then does the helper hear whose voice each segment is
        let speaker_on = super::always::Cfg::of(&pr).speaker; if speaker_on && engine == "local" { args.push("--speaker".into()) }
        cmd.args(args).current_dir("/").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
        let Ok(mut child) = cmd.spawn() else { return self.fail(hub, client, &thread, NO_HELPER) };
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else { return self.fail(hub, client, &thread, NO_HELPER) };
        let (tx, mut rx) = mpsc::channel::<Vec<u8>>(64);
        tokio::spawn(async move { while let Some(b) = rx.recv().await { if stdin.write_all(&b).await.is_err() { break } } });
        let key = if upload { hex::encode(pairing::urandom(16)) } else { String::new() };
        let (ctl_tx, ctl_rx) = mpsc::unbounded_channel();
        let browser_owner = crate::net::start::registry(&hub.cfg.home).and_then(|r| r.browser_owner(client));
        let upload_info = if browser_owner.is_some() { json!({"session":key}) }
            else if upload { json!({"path":format!("/voice/in?s={key}")}) } else { json!({"path":""}) };
        let id = { let mut g = self.st.lock().unwrap(); g.next += 1; g.cut.remove(&client); let id = g.next; g.live = Some(Live { browser_owner, chunk_window: Instant::now(), chunks: 0, accepted_bytes: 0, always, id, client, thread: thread.clone(), key: key.clone(), upload, audio: Some(tx), got: Arc::new(Mutex::new(Got { bytes: 0, at: self.clock.now(), began: self.clock.now(), resumes: false })), asked: None, stopped: None, ctl: ctl_tx.clone() }); id };
        let auto_send = super::auto_send_enabled(&pr);
        self.with(&thread, |x| { x.auto_send = auto_send; x.begin(); x.engine = engine.to_string(); x.always = always; });
        self.tell(hub, client, &thread);
        if upload { hub.push(client, frame(&thread, "audio", upload_info.clone())); }
        let reader = Reader::new(d, engine == "local", draft, caret).with_cmds(super::cmds::Cmds::of(&pr)).with_eot(super::eot::Cfg::of(&pr)).with_auto_send(auto_send)
            .with_stt(if engine == "local" { vdict::model_id(&model) } else { "gpt-live-transcribe" });
        let ac = super::always::Cfg::of(&pr);
        let reader = if always { let r = reader.with_gate(ac.gate); if ac.speaker { r.with_speaker(super::speaker::Print::load(&home)) } else { r } } else { reader };
        { let (v, hub, thread, engine) = (self.clone(), hub.clone(), thread.clone(), engine.to_string()); tokio::spawn(async move { let _hold = hold; v.read(hub, client, id, thread, engine, reader, child, stdout, ctl_rx, ctl_tx).await }); }
        upload_info
    }
    async fn read(self: Arc<Self>, hub: Arc<Hub>, client: u64, id: u64, mut thread: String, engine: String, mut r: Reader, mut child: tokio::process::Child, stdout: tokio::process::ChildStdout, mut ctl: mpsc::UnboundedReceiver<Ctl>, me: mpsc::UnboundedSender<Ctl>) {
        let mut lines = BufReader::new(stdout).lines(); let mut tick = tokio::time::interval(Duration::from_secs(1));
        // the end-of-turn countdown: when it ends, and the pause it is about
        let mut due: Option<(tokio::time::Instant, u64)> = None;
        loop {
            if self.st.lock().unwrap().live.as_ref().map(|l| l.id) != Some(id) { return } // cut off: the thread may be another session's by now (the helper dies with `child`)
            let at = due.map(|d| d.0);
            tokio::select! {
                l = lines.next_line() => { let Ok(Some(l)) = l else { break };
                    // the person's own dictation (the mic button, not always-on): each segment's voice teaches the voiceprint (speaker.rs), on this machine
                    if l.contains("\"event\":\"voice\"") && !self.st.lock().unwrap().live.as_ref().map_or(true, |x| x.always) {
                        if let Ok(o) = serde_json::from_str::<Value>(&l) { let (home, hub2) = (hub.cfg.home.clone(), hub.clone());
                            let emb: Vec<f32> = o["emb"].as_array().map(|a| a.iter().filter_map(|x| x.as_f64().map(|f| f as f32)).collect()).unwrap_or_default();
                            tokio::spawn(async move { let n = tokio::task::spawn_blocking(move || { let mut p = super::speaker::Print::load(&home); p.add(&emb); p.save(&home); p.n }).await.unwrap_or(0); hub2.set_info("voice.print", &n.to_string()).await; }); }
                    }
                    let outs = self.with(&thread, |d| r.step(&l, d, &engine));
                    // always on: the message was said to a name first ("Bub, …"): it goes there
                    if let Some(name) = outs.iter().find_map(|o| if let Out::Route(n) = o { Some(n.clone()) } else { None }) {
                        if let Some(t) = route_to(&hub, &name).await.filter(|t| *t != thread) { self.retarget(&hub, client, id, &mut thread, &t); }
                    }
                    self.out(&hub, client, &thread, &r, outs, &me, &mut due).await;
                }
                Some(c) = ctl.recv() => {
                    let outs = match c { Ctl::End(gone) => { let _ = child.start_kill(); let _ = child.wait().await; let _ = gone.send(()); return }
                        Ctl::Cut(n, seq) => self.with(&thread, |d| r.cut(n, seq, d)), Ctl::Hold => r.eot_hold(),
                        Ctl::AutoSend => { let on = auto_send_now(&hub).await; self.with(&thread, |d| d.auto_send = on); self.tell(&hub, client, &thread); r.set_auto_send(on) }
                        Ctl::Jev(gen, p) => r.eot_answer(gen, p),
                        Ctl::Target(t) => { if !r.started() && !t.is_empty() && t != thread { self.retarget(&hub, client, id, &mut thread, &t); } vec![] } };
                    self.out(&hub, client, &thread, &r, outs, &me, &mut due).await;
                }
                _ = async { match at { Some(t) => tokio::time::sleep_until(t).await, None => std::future::pending().await } } => {
                    let gen = due.take().map_or(0, |d| d.1);
                    let outs = if auto_send_now(&hub).await { r.eot_fire(gen) } else { self.with(&thread, |d| d.auto_send = false); r.set_auto_send(false) };
                    self.out(&hub, client, &thread, &r, outs, &me, &mut due).await;
                }
                _ = tick.tick() => {
                    let auto_now = auto_send_now(&hub).await;
                    let mut outs = if !auto_now { r.set_auto_send(false) } else { vec![] };
                    outs.extend(self.with(&thread, |d| { d.auto_send = auto_now; r.idle(Instant::now()) }));
                    self.out(&hub, client, &thread, &r, outs, &me, &mut due).await;
                    if !hub.is_attached(client) { self.close_audio(id) } // the client went away: nobody is listening to this microphone
                    let late = self.st.lock().unwrap().live.as_ref().filter(|l| l.id == id).and_then(|l| l.stopped).map_or(false, |t| self.clock.now() > t + STOP_LIMIT);
                    if late { let _ = child.start_kill(); }
                }
            }
        }
        let code = tokio::time::timeout(Duration::from_secs(5), child.wait()).await.ok().and_then(|r| r.ok()).and_then(|s| s.code());
        { let mut g = self.st.lock().unwrap(); let Some(l) = g.live.take_if(|l| l.id == id) else { return }; if l.upload { g.past = Some((l.key, l.got)) } }
        self.freed.notify_waiters();
        let auto_now = auto_send_now(&hub).await;
        self.with(&thread, |d| { d.auto_send = auto_now; d.idle(); if code != Some(0) && d.err.is_empty() { d.err = "the voice helper stopped".into() } });
        self.tell(&hub, client, &thread);
        // always on: it listens again unless the person muted it, it is paused (the watcher starts it when that ends) or nobody is there
        let again = { let mut g = self.st.lock().unwrap(); match g.always.as_mut() { Some(a) if !a.off && a.paused.is_empty() && hub.is_attached(client) => { a.params["thread"] = json!(thread); Some(a.params.clone()) } _ => None } };
        if let Some(p) = again { self.with(&thread, |d| d.err.clear()); tokio::time::sleep(Duration::from_secs(1)).await; let _ = self.again(hub.clone(), client, p).await; }
    }
    /// Always on: start again (boxed: start, read and watch reach one another).
    fn again(self: &Arc<Self>, hub: Arc<Hub>, client: u64, p: Value) -> std::pin::Pin<Box<dyn std::future::Future<Output = Value> + Send>> { let v = self.clone(); Box::pin(async move {
        // a start on its way may come to nothing: wait and see. Switched off meanwhile: no
        while v.st.lock().unwrap().starting.is_some() { tokio::time::sleep(Duration::from_millis(100)).await }
        if !v.st.lock().unwrap().always.as_ref().is_some_and(|a| !a.off) { return json!({"path": ""}) }
        v.start(&hub, client, &p).await }) }
    /// Always on: the message goes to another thread from here on (its strip shows there).
    fn retarget(&self, hub: &Hub, client: u64, id: u64, thread: &mut String, to: &str) {
        let from = std::mem::replace(thread, to.to_string());
        { let mut g = self.st.lock().unwrap(); if let Some(l) = g.live.as_mut().filter(|l| l.id == id) { l.thread = to.to_string() } if let Some(a) = g.always.as_mut() { a.params["thread"] = json!(to) } }
        let st = self.with(&from, |d| { let s = d.clone(); d.idle(); s }); self.with(to, |d| *d = st);
        self.tell(hub, client, &from); self.tell(hub, client, to);
    }
    /// Always on: pauses for a lock, a call or the background (always.rs `pause_reason`) and listens again after; at once when it is turned on, then every 2 s while it is on.
    /// What does not answer in time stays as it was; before the first answer the microphone is not opened.
    async fn watch(self: Arc<Self>, hub: Arc<Hub>) {
        let (mut machine, mut known) = (Machine::default(), Shown::default());
        loop {
            let _ = tokio::time::timeout(Duration::from_secs(2), self.wake.notified()).await;
            let Some((focused, off, params)) = ({ let mut g = self.st.lock().unwrap(); g.always.as_mut().map(|a| { if a.off { a.watching = false } (a.focused, a.off, a.params.clone()) }) }) else { break };
            if off { break }
            let cfg = super::always::Cfg::of(&prefs(&hub).await);
            // a client that records pauses by itself (a phone when its app is not open, a window by its own machine: voice_pause.rs there); this machine's lock and microphone are not its
            let why = if s(&params, "src") == "client" { known = Shown::default(); String::new() } else {
                let (apps, locked) = self.look(&mut machine, cfg.ignore.clone()).await; known = (apps.after(known.0), locked.after(known.1));
                blind(&hub, match (known.1 == Ask::Not, known.0 == Ask::Not) { (true, true) => "lock,call", (true, _) => "lock", (_, true) => "call", _ => "" }).await;
                super::always::pause_reason(&cfg, &known.0, &known.1, focused) };
            // as it is after the look, which takes a moment: a stop meanwhile holds, and another client may have it now
            let Some((client, paused, params)) = self.st.lock().unwrap().always.as_mut().filter(|a| !a.off && (a.params["src"] == "client") == (params["src"] == "client")).map(|a| {
                let mut p = a.params.clone();
                // told of a pause, the client forgets where its caret was: then the words go to the end of what is typed
                if !why.is_empty() { if let Some(t) = a.typed.as_mut() { t.1 = Value::Null } } else if let Some((draft, caret)) = a.typed.take() { p["draft"] = draft; p["caret"] = caret }
                (a.client, std::mem::replace(&mut a.paused, why.clone()), p)
            }) else { continue };
            let thread = s(&params, "thread").to_string();
            if why != paused {
                self.with(&thread, |d| { d.paused = why.clone(); d.always |= !why.is_empty(); });
                if !why.is_empty() { let id = self.st.lock().unwrap().live.as_ref().filter(|l| l.always).map(|l| l.id); if let Some(id) = id { self.close_audio(id) } self.tell(&hub, client, &thread); }
                else if paused == NOT_LOOKED || self.st.lock().unwrap().live.is_none() { let _ = self.again(hub.clone(), client, params).await; }
            }
            #[cfg(test)] self.looks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
    async fn look(&self, machine: &mut Machine, ignore: Vec<String>) -> Shown {
        #[cfg(test)] if let Some(m) = self.seen.get() { return m.lock().unwrap().clone() }
        let mut m = std::mem::take(machine); let Ok((m, shown)) = tokio::task::spawn_blocking(move || { let s = m.look(&ignore); (m, s) }).await else { return (Ask::Failed, Ask::Failed) }; *machine = m; shown
    }
    /// What a reader's step gives, to the client: each edit with the session's cut count and its number (`Reader::cut`); an end-of-turn question
    /// goes to Jev (its answer comes back on `me`), a countdown is timed in `due`, an end-of-turn send is counted for the undo log.
    async fn out(&self, hub: &Arc<Hub>, client: u64, thread: &str, r: &Reader, outs: Vec<Out>, me: &mpsc::UnboundedSender<Ctl>, due: &mut Option<(tokio::time::Instant, u64)>) {
        for o in outs { match o {
            Out::Ask(a) => {
                let cfg = super::eot::Cfg::of(&prefs(hub).await);
                if !cfg.jev { let _ = me.send(Ctl::Jev(a.gen, None)); continue }
                let (hub, me, th) = (hub.clone(), me.clone(), thread.rsplit('|').next().unwrap_or("").to_string());
                tokio::spawn(async move {
                    let last = hub.page(&th, 0, 32).await.ok().and_then(|p| p.rows.into_iter().filter(|r| r.kind == "msg" && r.role == "assistant" && r.thread == th).max_by_key(|r| r.seq)).map(|r| r.text).unwrap_or_default();
                    let st = super::eot::state(&a.draft, a.pause_ms, a.audio, &last);
                    // over the limit, or failing: the audio model decides alone (eot::decide)
                    let p = match tokio::time::timeout(Duration::from_millis(super::eot::JEV_LIMIT_MS), super::jev::ask(&hub.cfg.home, &cfg.model, &st, 2)).await {
                        Ok(Ok((p, ms))) => { hub.set_info("voice.eot.last", &json!({"by": "jev", "p": p, "ms": ms}).to_string()).await; Some(p) }
                        Ok(Err(e)) => { eprintln!("voice: Jev: {e}"); hub.set_info("voice.eot.last", &json!({"by": "audio", "error": e}).to_string()).await; None }
                        Err(_) => { hub.set_info("voice.eot.last", &json!({"by": "audio", "error": format!("over {} ms", super::eot::JEV_LIMIT_MS)}).to_string()).await; None }
                    };
                    let _ = me.send(Ctl::Jev(a.gen, p));
                });
            }
            Out::Countdown(ms, by) => {
                *due = (ms > 0).then(|| (tokio::time::Instant::now() + Duration::from_millis(ms), r.eot_counting().unwrap_or(0)));
                hub.push(client, frame(thread, "countdown", json!({"ms": ms, "by": by})));
            }
            Out::AutoSent => {
                self.st.lock().unwrap().auto.insert(thread.to_string(), Instant::now());
                let l = super::eot::Learned::parse(&prefs(hub).await.get(super::eot::LEARNED).cloned().unwrap_or_default()).after(false);
                let _ = commit(hub, &[(super::eot::LEARNED.to_string(), l.text())]).await;
            }
            Out::Edit(e) => { hub.push(client, frame(thread, "edit", json!({"del": e.del, "ins": e.ins, "adv": e.adv, "to": e.to, "back": e.back, "cut": r.cuts, "seq": r.seq}))); }
            // a voice command: the client sends (or steers) the draft it has now, or clears it, with its undo window; `cut` is the count it takes
            Out::Command(c) => {
                // the mark the client sends it with (voice/mark.rs): always on's, else how it was ended (end of turn, a spoken command)
                let always = self.st.lock().unwrap().live.as_ref().map_or(false, |l| l.always);
                let mut m = r.sent_meta().cloned().unwrap_or_else(|| r.meta("command")); if always { m.via = "always".into() }
                hub.push(client, frame(thread, "command", json!({"cmd": c, "cut": r.cuts, "voice": m.json()})));
            }
            // with every change of state: what is known of the draft dictated so far, for a Send by the button (voice/mark.rs)
            Out::View => { self.tell(hub, client, thread); hub.push(client, frame(thread, "meta", json!({"voice": r.meta("dictated").json()}))); }
            Out::Route(_) => {} // the read loop moved the session to the named thread already
            Out::Level(v) => { hub.push(client, frame(thread, "level", json!({"v": v}))); }
        } }
    }
    /// The person stopped it, at the client `by` (None: not at the one that records, as far as is known). A client that records and did not say so itself is told
    /// (`stop`), so its microphone goes off now and not when the session has ended.
    fn stop(self: &Arc<Self>, hub: &Hub, by: Option<u64>) {
        // cut off, a client ends its recorder and says so (the web page, a window): that is not a stop of the session that took its place
        if let Some(at) = by.and_then(|c| self.st.lock().unwrap().cut.remove(&c)) { if self.clock.now() < at + OWN_STOP { return } }
        // its own start still waits for its turn: it is not wanted any more
        if let Some(s) = self.st.lock().unwrap().starting.as_mut().filter(|s| Some(s.0) == by) { s.1 = true }
        // always-on is muted (it starts again only when turned on)
        let was = { let mut g = self.st.lock().unwrap(); g.always.as_mut().map(|a| { a.off = true; a.paused.clear(); s(&a.params, "thread").to_string() }) };
        if let Some(t) = was { self.with(&t, |d| { d.always = false; d.paused.clear(); }) }
        let (id, upload, client, thread, t0, first) = { let mut g = self.st.lock().unwrap(); let Some(l) = g.live.as_mut() else { return }; let first = l.asked.is_none(); (l.id, l.upload, l.client, l.thread.clone(), *l.asked.get_or_insert_with(|| self.clock.now()), first) };
        if by != Some(client) { hub.push(client, frame(&thread, "stop", json!({}))); }
        if !upload { return self.close_audio(id) }
        if !first { return }
        let (v, elsewhere) = (self.clone(), by != Some(client));
        tokio::spawn(async move { loop {
            let closes = { let g = v.st.lock().unwrap(); let Some(l) = g.live.as_ref().filter(|l| l.id == id && l.audio.is_some()) else { return };
                let (got, hard) = (l.got.lock().unwrap(), t0 + STOP_HARD); if got.resumes { hard } else if elsewhere { t0 + UPLOAD_GRACE } else { hard.min(got.at.max(t0) + UPLOAD_GRACE) } };
            if v.clock.now() >= closes { return v.close_audio(id) } v.clock.until(closes).await;
        } });
    }
    /// Sound from a browser is arriving, its request not whole yet; `first`: the first of that request.
    pub(crate) fn browser_heard(&self, owner: &str, key: &str, first: bool) { if let Some(l) = self.st.lock().unwrap().live.as_ref().filter(|l| l.browser_owner.as_deref() == Some(owner) && l.key == key) { let mut g = l.got.lock().unwrap(); g.at = self.clock.now(); if first { g.began = g.at } } }
    /// A piece of a client's audio into the helper's stdin; None when no session has this key.
    pub(crate) fn browser_chunk(&self, owner: &str, key: &str, body: Vec<u8>, end: bool) -> Result<u64, &'static str> {
        let mut g = self.st.lock().unwrap();
        let live = g.live.as_mut().filter(|l| l.browser_owner.as_deref() == Some(owner)
            && !key.is_empty() && l.key == key).ok_or("403 Forbidden")?;
        if live.chunk_window.elapsed().as_secs() >= 1 {
            live.chunk_window = Instant::now();
            live.chunks = 0;
        }
        if live.chunks >= 64 { return Err("429 Too Many Requests") }
        live.chunks += 1;
        let tx = live.audio.as_ref().ok_or("409 Conflict")?;
        let total = browser_audio_total(live.accepted_bytes, body.len())?;
        if !body.is_empty() { live.got.lock().unwrap().at = self.clock.now(); tx.try_send(body).map_err(|_| "429 Too Many Requests")?; }
        live.accepted_bytes = total;
        if end { live.audio = None; live.stopped.get_or_insert_with(|| self.clock.now()); }
        Ok(live.client)
    }

    fn sink(&self, key: &str) -> Option<(u64, Option<mpsc::Sender<Vec<u8>>>, Arc<Mutex<Got>>)> { let g = self.st.lock().unwrap(); g.live.as_ref().filter(|l| l.browser_owner.is_none() && !l.key.is_empty() && l.key == key).map(|l| (l.id, l.audio.clone(), l.got.clone())) }
    /// How much the session of this key was given, when it is the last one that ended.
    fn past(&self, key: &str) -> Option<u64> { self.st.lock().unwrap().past.as_ref().filter(|p| !key.is_empty() && p.0 == key).map(|p| p.1.lock().unwrap().bytes) }

    /// What the hub finds out for Settings, published as info for every client.
    async fn refresh(&self, hub: &Arc<Hub>) -> Value {
        let home = hub.cfg.home.clone(); let masked = words::mask(text_of(&key_path(&home)).trim()); hub.set_info("voice.key", &masked).await;
        hub.set_info("voice.eot.key", if super::jev::key().is_some() { "set" } else { "" }).await;
        hub.set_info("voice.print", &super::speaker::Print::load(&home).n.to_string()).await;
        let (mut devs, mut local) = (json!({"default": "", "devices": []}), json!({"error": "The voice helper is not installed beside Backplane."}));
        if let Some(bin) = exe(&home) {
            let run = |args: Vec<String>| { let mut c = proc::tokio_cmd(Kind::Local, &bin); c.args(args).stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true); async move { tokio::time::timeout(Duration::from_secs(10), c.output()).await.ok().and_then(|r| r.ok()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default() } };
            let event = |t: &str, ev: &str| t.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|o| o["event"] == ev);
            if let Some(mut o) = event(&run(vec!["devices".into()]).await, "devices") { o.as_object_mut().map(|m| m.remove("event")); devs = o }
            if let Some(mut o) = event(&run(vec!["local-status".into(), "--local-dir".into(), local_dir(&home).to_string_lossy().into_owned()]).await, "local") { o.as_object_mut().map(|m| m.remove("event")); local = o }
        }
        hub.set_info("voice.devices", &devs.to_string()).await; hub.set_info("voice.local", &local.to_string()).await;
        json!({"voiceKey": masked, "voiceDevices": devs.to_string(), "local": local})
    }
    /// Downloads or removes a model; its progress goes out as info, so Settings follows it wherever it is open.
    async fn job(self: Arc<Self>, hub: Arc<Hub>, client: u64, cmd: &'static str, model: String) {
        let busy = format!("{}:{model}", if cmd == "local-remove" { "remove" } else { "install" });
        let mut last = json!({"busy": busy}); hub.set_info("voice.job", &last.to_string()).await; self.page(&hub, client).await;
        let home = hub.cfg.home.clone(); botnet::mkdir(&local_dir(&home)); let mut err = String::new();
        let child = exe(&home).ok_or("The voice helper could not start. Check that it is installed beside Backplane.").and_then(|bin| { let mut c = proc::tokio_cmd(Kind::Net, bin); c.args([cmd, "--local-dir", &local_dir(&home).to_string_lossy(), "--model", &model]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true); c.spawn().map_err(|_| "The voice helper could not start. Check that it is installed beside Backplane.") });
        match child {
            Err(e) => err = e.to_string(),
            Ok(mut c) => {
                let mut lines = BufReader::new(c.stdout.take().unwrap()).lines();
                while let Ok(Some(l)) = lines.next_line().await {
                    let Ok(mut o) = serde_json::from_str::<Value>(&l) else { continue };
                    match s(&o, "event") {
                        "progress" => { o["busy"] = json!(busy); last = o; hub.set_info("voice.job", &last.to_string()).await; self.page(&hub, client).await; }
                        "error" if err.is_empty() => err = s(&o, "error").to_string(),
                        _ => {}
                    }
                }
                let code = c.wait().await.ok().and_then(|s| s.code());
                if err.is_empty() && code != Some(0) { err = "The voice helper stopped before finishing. Try the download again.".into() }
            }
        }
        self.refresh(&hub).await; if let Some(r) = resident::of(&home) { r.kick() }
        hub.set_info("voice.job", &if err.is_empty() { String::new() } else { json!({"error": err}).to_string() }).await;
        self.st.lock().unwrap().job = false; self.page(&hub, client).await;
    }
    async fn page(&self, hub: &Arc<Hub>, client: u64) { let rows = page::phone_rows(&prefs(hub).await, &hub.info_now()); hub.push(client, frame("", "page", json!({"rows": rows}))); }
    async fn op_job(self: &Arc<Self>, hub: &Arc<Hub>, client: u64, cmd: &'static str, model: &str) -> Result<(), String> {
        if crate::copy::on() { return Err("A hub on a copied log cannot install or remove voice models.".into()) }
        { let mut g = self.st.lock().unwrap(); if g.job { return Err("A model operation is already running.".into()) } g.job = true; }
        let (v, h, m) = (self.clone(), hub.clone(), vdict::model_id(model).to_string()); tokio::spawn(async move { v.job(h, client, cmd, m).await }); Ok(())
    }
    async fn act(&self, hub: &Arc<Hub>, client: u64, p: &Value) -> Result<(), String> {
        let thread = s(p, "thread"); let pr = prefs(hub).await;
        // a send while dictating: the words up to the client's last edit (`seq`) went with it; `cut` counts the client's sends this session
        if let (Some(n), true) = (p["cut"].as_u64(), s(p, "action") == "voice-clear") { let g = self.st.lock().unwrap(); if let Some(l) = g.live.as_ref().filter(|l| l.thread == thread) { let _ = l.ctl.send(Ctl::Cut(n, p["seq"].as_u64().unwrap_or(0))); } }
        match s(p, "action") {
            // always on: the window's focus (for "pause while in the background"), and the thread now open (the next message goes there)
            "voice-focus" => { if let Some(a) = self.st.lock().unwrap().always.as_mut() { a.focused = s(p, "value") != "0" } return Ok(()) }
            "voice-target" => { let g = self.st.lock().unwrap(); if let Some(l) = g.live.as_ref().filter(|l| l.always) { let _ = l.ctl.send(Ctl::Target(s(p, "value").to_string())); } return Ok(()) }
            // Undo on a message just sent by voice: still queued, it is taken out; its turn running, it stops (the words go back into the draft, the client's part)
            "voice-undo" => {
                let msg = s(p, "value").to_string(); let th = thread.rsplit('|').next().unwrap_or("").to_string();
                let last = { let m = hub.model().await; m.threads.get(&th).map(|t| t.last_user_msg.clone()).unwrap_or_default() };
                let caller = Caller { gen: String::new(), client };
                if let Some(h) = hub.rpc_for("queue.remove") { let _ = h.call(hub, &caller, &json!(0), "queue.remove", &json!({"thread": th, "msg": msg})).await; }
                if last == msg { if let Some(h) = hub.rpc_for("turn.interrupt") { let _ = h.call(hub, &caller, &json!(0), "turn.interrupt", &json!({"thread": th})).await; } }
                return Ok(())
            }
            // Keep talking, in an end-of-turn countdown
            "voice-hold" => { let g = self.st.lock().unwrap(); if let Some(l) = g.live.as_ref().filter(|l| l.thread == thread) { let _ = l.ctl.send(Ctl::Hold); } return Ok(()) }
            // Undo of a voice send: when it was an end-of-turn send a moment ago, the threshold learns to wait a little more (only here, never sent)
            "voice-undid" => {
                let recent = self.st.lock().unwrap().auto.remove(thread).map_or(false, |t| t.elapsed() < Duration::from_secs(15));
                if recent { let l = super::eot::Learned::parse(&pr.get(super::eot::LEARNED).cloned().unwrap_or_default()).after(true); commit(hub, &[(super::eot::LEARNED.to_string(), l.text())]).await?; }
                return Ok(())
            }
            _ => {}
        }
        let a = self.with(thread, |d| d.act(s(p, "action"), s(p, "value"), s(p, "draft"), &|k| pr.get(k).cloned().unwrap_or_default()));
        commit(hub, &a.settings).await?;
        if let Some(t) = a.draft { hub.push(client, frame(thread, "draft", json!({"text": t}))); }
        self.tell(hub, client, thread); Ok(())
    }
    /// What pauses always-on was changed at `client`: a window that records looks for it itself. `running`: nobody starts it for this.
    async fn pauses(&self, hub: &Hub, client: u64) {
        let pr = prefs(hub).await; let on = super::always::Cfg::of(&pr).on; let had = self.st.lock().unwrap().always.as_ref().map(|a| a.client);
        for c in std::iter::once(client).chain(had.filter(|c| *c != client)) { hub.push(c, always_frame(&pr, on, true)); }
    }
    /// Both the Voice page and limits.set can change an active session. Read the latest value on receipt.
    pub(crate) fn auto_send_changed(&self) {
        if let Some(live) = &self.st.lock().unwrap().live { let _ = live.ctl.send(Ctl::AutoSend); }
    }
    /// A button of the Voice page (`voice-op`), or a line typed to the dictionary (`voice-term`), or a `setting`.
    pub async fn page_act(self: &Arc<Self>, hub: &Arc<Hub>, client: u64, action: &str, value: &str) -> Result<(), String> {
        match action {
            "setting" => {
                let (k, v) = value.split_once('=').unwrap_or((value, "")); if !k.starts_with("voice.") { return Err("not a voice setting".into()) } commit(hub, &[(k.to_string(), v.to_string())]).await?; if let Some(r) = resident::of(&hub.cfg.home) { r.kick() }
                if k == super::AUTO_SEND { self.auto_send_changed(); }
                if k == super::always::SPEAKER && v == "on" { if let Some(r) = resident::of(&hub.cfg.home) { r.may_fetch() } }
                if [super::always::PAUSE_LOCK, super::always::PAUSE_CALL, super::always::PAUSE_AWAY].contains(&k) { self.pauses(hub, client).await }
                // always on turned on: this client starts it in its open thread; off: it stops
                if k == super::always::ON { if v == "on" { hub.push(client, always_frame(&prefs(hub).await, true, false)); } else {
                    self.stop(hub, None); let had = self.st.lock().unwrap().always.take().map(|a| a.client);
                    for c in std::iter::once(client).chain(had.filter(|c| *c != client)) { hub.push(c, frame("", "always", json!({"want": false}))); }
                } }
            }
            "voice-term" => commit(hub, &page::term_settings(value)).await?,
            // no phrase typed changes nothing (Default is a button of its own): an untouched box is empty whatever is set
            "voice-phrases" => { let set = page::phrases_setting(value); if !set.1.is_empty() { commit(hub, &[set]).await? } }
            "voice-always-ignore" => { commit(hub, &[(super::always::IGNORE.to_string(), value.split(',').map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", "))]).await?; self.pauses(hub, client).await }
            "voice-jev-model" => commit(hub, &[(super::eot::MODEL.to_string(), value.trim().to_string())]).await?,
            "voice-op" => { self.op(hub, client, value).await?; }
            _ => return Err("unknown voice action".into()),
        }
        self.page(hub, client).await; Ok(())
    }
    async fn op(self: &Arc<Self>, hub: &Arc<Hub>, client: u64, value: &str) -> Result<(), String> {
        let (o, m) = value.split_once(':').unwrap_or((value, ""));
        match o {
            "status" => { self.refresh(hub).await; Ok(()) }
            "install" => self.op_job(hub, client, "local-install", m).await,
            "remove" => self.op_job(hub, client, "local-remove", m).await,
            "speaker-reset" => { remove_setting(super::speaker::path(&hub.cfg.home))?; hub.set_info("voice.print", "0").await; Ok(()) }
            "jev-test" => {
                let model = super::eot::Cfg::of(&prefs(hub).await).model; hub.set_info("voice.eot.test", "").await;
                let v = match super::jev::test(&hub.cfg.home, &model).await { Ok(r) => json!({"results": r.iter().map(|(d, p, ms)| json!({"draft": d, "p": p, "ms": ms})).collect::<Vec<_>>()}), Err(e) => json!({"error": e}) };
                hub.set_info("voice.eot.test", &v.to_string()).await; Ok(())
            }
            "unkey" => { remove_setting(key_path(&hub.cfg.home))?; self.refresh(hub).await; Ok(()) }
            _ => Err("unknown voice request".into()),
        }
    }
}
fn remove_setting(file: std::path::PathBuf) -> Result<(), String> {
    match std::fs::remove_file(file) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Could not remove the voice setting: {e}")),
    }
}

/// Settings from a chip, in one batch (a blank value removes an entry).
pub async fn commit(hub: &Hub, kv: &[(String, String)]) -> Result<(), String> {
    if kv.is_empty() { return Ok(()) }
    let at = now_ms() / 1000; let batch: Vec<Value> = kv.iter().map(|(k, v)| json!({"$": "SettingSet", "key": k, "value": v, "at": at})).collect();
    hub.commit_many(&batch).await.map(|_| ()).map_err(|e| format!("{e:#}"))
}
/// A term for the dictionary, from a bot's `voice_dictionary_add`.
pub async fn add_term(hub: &Hub, term: &str) -> Result<(), String> { if !vdict::line_ok(term) { return Err("a term to add".into()) } commit(hub, &[super::dictation::entry_kv(term)]).await }
fn set_key(home: &Path, key: &str) -> Result<(), String> {
    let k = key.trim(); if !words::openai_ok(k) { return Err("that is not an OpenAI API key (they start with sk-)".into()) }
    botnet::mkdir(&home.join("secrets")); if botnet::write_secret(&key_path(home), &format!("{k}\n")) { Ok(()) } else { Err("the key could not be written".into()) }
}

pub struct VoiceRpc(pub Arc<Voice>);
impl RpcHandler for VoiceRpc {
    fn methods(&self) -> &'static [&'static str] { &["bots.voice"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, who: &'a Caller, id: &'a Value, _m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let ok = |mut b: Value| { b["t"] = json!("reply"); b["id"] = id.clone(); b["ok"] = json!(true); b };
            let no = |e: String| json!({"t":"reply","id":id,"ok":false,"error":e});
            let done = |r: Result<(), String>| r.map_or_else(&no, |()| ok(json!({})));
            let home = &hub.cfg.home; let v = &self.0;
            vec![match s(p, "op") {
                "api-add" if s(p, "name") == page::KEY_NAME => match set_key(home, s(p, "value")) { Ok(()) => { let b = v.refresh(hub).await; ok(b) } Err(e) => no(e) },
                "api-add" | "api-del" => crate::settings::keys_rpc::answer(home, id, p),
                "status" => { let mut b = v.refresh(hub).await; b["apiKeys"] = json!(crate::settings::keys::names_kept(home)); ok(b) }
                "key" => match set_key(home, s(p, "key")) { Ok(()) => { let b = v.refresh(hub).await; ok(b) } Err(e) => no(e) },
                "unkey" => done(v.op(hub, who.client, "unkey").await),
                "add" => done(add_term(hub, s(p, "term")).await),
                "start" => { let b = v.start(hub, who.client, p).await; ok(b) }
                "stop" => { v.stop(hub, Some(who.client)); ok(json!({})) }
                "view" => ok(json!({"view": v.view(s(p, "thread"))})),
                // a client starting up: whether always-on is wanted (then it starts it), and whether it is already running
                "always" => { let pr = prefs(hub).await; let want = super::always::Cfg::of(&pr).on; let running = v.st.lock().unwrap().always.as_ref().map_or(false, |a| !a.off && hub.is_attached(a.client));
                    hub.push(who.client, always_frame(&pr, want, running)); ok(json!({"want": want, "running": running})) }
                "act" => done(v.act(hub, who.client, p).await),
                "page" => { let rows = page::phone_rows(&prefs(hub).await, &hub.info_now()); ok(json!({"rows": rows})) }
                "page-act" => done(v.page_act(hub, who.client, s(p, "action"), s(p, "value")).await),
                "install" => done(v.op_job(hub, who.client, "local-install", s(p, "model")).await),
                "remove" => done(v.op_job(hub, who.client, "local-remove", s(p, "model")).await),
                _ => no("unknown voice request".into()),
            }]
        })
    }
}

/// `POST /voice/in?s=<key>[&at=<n>][&end=1]`: a client's audio, 16 kHz mono s16le, in order, into the helper of the session it started. The body goes straight to the helper's stdin.
/// `at`: where this body begins, in bytes since the start. What the helper has already is skipped, so a request that broke may be sent again, and the reply ends in how much it has.
pub struct VoiceIn(pub Arc<Voice>);
impl HttpHandler for VoiceIn {
    fn routes(&self) -> &'static [&'static str] { &["/voice/in"] }
    fn takes_body(&self) -> bool { true }
    fn call<'a>(&'a self, _hub: &'a Arc<Hub>, _req: &'a Req) -> Fut<'a, HttpReply> { Box::pin(async { HttpReply::text("405 Method Not Allowed", "POST only") }) }
    fn call_body<'a>(&'a self, _hub: &'a Arc<Hub>, req: &'a Req, mut body: Body<'a>) -> Fut<'a, HttpReply> {
        Box::pin(async move {
            if req.method != "POST" { return HttpReply::text("405 Method Not Allowed", "POST only") }
            if body.len > PIECE_MAX { return HttpReply::text("413 Payload Too Large", "too big") }
            let (key, mut pos) = (req.param("s"), req.param("at").parse::<u64>().ok());
            let len = body.len;
            let Some((id, tx, got)) = self.0.sink(&key) else {
                // read first: a reply over unread sound can be cut off with the connection
                if body.proceed().await.is_ok() { let _ = tokio::io::copy(&mut body, &mut tokio::io::sink()).await; }
                // the reply to its last request was lost: the client asks again, and all of it did arrive
                return match (self.0.past(&key), pos) { (Some(n), Some(at)) if at.saturating_add(len) <= n => HttpReply::text("200 OK", &format!("ok {n}")), (Some(n), Some(_)) => HttpReply::text("404 Not Found", &format!("no such session {n}")), _ => HttpReply::text("404 Not Found", "no such session") }
            };
            if body.proceed().await.is_err() { return HttpReply::text("400 Bad Request", "gone") }
            // held only while a piece goes in: once the sound is closed, a request that is still being read does not keep the helper listening
            let tx = tx.map(|t| t.downgrade());
            let known = pos.is_some(); if known { got.lock().unwrap().resumes = true }
            let mut buf = vec![0u8; 16 << 10]; let (mut missed, mut first) = (false, true);
            loop {
                let n = match body.read(&mut buf).await { Ok(0) => break, Ok(n) => n, Err(_) => return HttpReply::text("400 Bad Request", "upload stopped") };
                let up = tx.as_ref().and_then(|t| t.upgrade()); let room = match &up { Some(t) => t.reserve().await.ok(), None => None };
                // two requests with the same sound (the first one's line broke, the hub is still reading it): whichever comes first is taken, under the lock
                let mut g = got.lock().unwrap(); g.at = self.0.clock.now(); if std::mem::take(&mut first) { g.began = g.at } let at = pos.unwrap_or(g.bytes); let skip = g.bytes.saturating_sub(at).min(n as u64) as usize;
                if skip < n { match room { Some(r) if at <= g.bytes => { r.send(buf[skip..n].to_vec()); g.bytes += (n - skip) as u64 } _ => missed = true } }
                pos = pos.map(|p| p.saturating_add(n as u64));
            }
            let has = got.lock().unwrap().bytes;
            // never an OK for sound nobody heard
            if missed { return HttpReply::text("409 Conflict", &format!("the session takes no more sound {has}")) }
            if req.param("end") == "1" { self.0.close_audio(id) }
            HttpReply::text("200 OK", &if known { format!("ok {has}") } else { "ok".into() })
        })
    }
}

/// The engine and model a hearing uses: `want` "" follows Settings, Voice; "local" the model chosen there, "local:<model>" that model, "openai" GPT-Live-Transcribe.
pub fn choose(p: &Prefs, home: &Path, want: &str) -> (&'static str, String) {
    let set = p.get("voice.model").cloned().unwrap_or_default();
    match want.split_once(':').map_or((want, ""), |(a, b)| (a, b)) {
        ("local", m) => ("local", vdict::model_id(if m.is_empty() { &set } else { m }).to_string()),
        ("openai", _) | ("cloud", _) => ("openai", String::new()),
        _ => (engine_of(p.get("voice.engine").map_or("auto", String::as_str), ready(home, &set)), vdict::model_id(&set).to_string()),
    }
}
/// A recording's words, corrected with the dictionary, what to ask about, the engine that heard them, and (from the local engine) each segment with
/// when it was said and how sure the engine was. `path` holds the audio, or a whole multipart form whose content type `ct` names. Err says why nothing was heard.
pub async fn hear_file(hub: &Hub, path: &Path, ct: &str, want: &str) -> Result<super::ringbox::Heard, String> {
    let home = hub.cfg.home.clone();
    let pr = prefs(hub).await; let (engine, model) = choose(&pr, &home, want);
    if engine == "openai" && text_of(&key_path(&home)).trim().is_empty() { return Err("no OpenAI key in Settings, Voice".into()) }
    if engine == "local" && !ready(&home, &model) { return Err(format!("the local model {model} is not downloaded (Settings, Voice)")) }
    let Some(bin) = exe(&home) else { return Err(NO_HELPER.into()) };
    let d = dict_of(&pr, &home); write_keywords(&home, &d);
    let p = |x: PathBuf| x.to_string_lossy().into_owned();
    let mut args = vec!["file".to_string(), p(path.to_path_buf()), "--content-type".to_string(), ct.to_string()];
    let hold = if engine == "local" { resident::of(&home).and_then(|r| r.server(&home, &model)) } else { None };
    if engine == "local" { args.extend(["--engine".to_string(), "local".to_string(), "--local-dir".to_string(), p(local_dir(&home)), "--model".to_string(), model.clone()]) }
    else { args.extend(["--key-file".to_string(), p(key_path(&home)), "--keywords-file".to_string(), p(keywords_path(&home))]) }
    if let Some((sock, _)) = &hold { args.extend(["--server".to_string(), sock.clone()]) }
    let mut c = proc::tokio_cmd(if engine == "local" { Kind::Local } else { Kind::Net }, &bin); c.args(args).current_dir("/").stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    let o = match tokio::time::timeout(Duration::from_secs(300), c.output()).await {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => return Err(format!("{} did not run: {e}", bin.display())),
        Err(_) => return Err("the voice helper took over 5 minutes".into()),
    };
    drop(hold); let out = String::from_utf8_lossy(&o.stdout);
    let evs: Vec<Value> = out.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect();
    let Some(done) = evs.iter().find(|o| o["event"] == "done") else { return Err(evs.iter().find(|o| o["event"] == "error").map_or("the voice helper stopped without words".to_string(), |e| s(e, "error").to_string())) };
    let heard = s(done, "text").trim().to_string();
    // a ring's note is its own message: a send phrase said at its end out of habit is not part of it
    let heard = super::cmds::Cmds::of(&pr).strip_send(&heard);
    let fx = d.fix(&vdict::words_text(&heard)); let text = vdict::text(&fx.words); let none: [&str; 0] = [];
    let note = words::note(&d.asks(&none, &vdict::VFix { words: vdict::words_text(&text), fixes: vec![], ask: fx.ask }));
    let segs: Vec<(i64, i64, i64, String)> = done["segments"].as_array().map(|a| a.iter().filter_map(|x| Some((x[0].as_i64()?, x[1].as_i64()?, x[2].as_i64()?, x[3].as_str()?.to_string()))).collect()).unwrap_or_default();
    let conf = segs.iter().map(|x| x.2).min();
    Ok(super::ringbox::Heard { model: if engine == "local" { model } else { "gpt-live-transcribe".to_string() }, text, unsure: note, conf, segs, at: now_ms() / 1000 })
}

/// Bub's chat (the uberbot's), where always-on dictation goes when no thread is open.
async fn bub_thread(hub: &Arc<Hub>) -> Option<String> { let b = hub.setting("uber.bot").await.filter(|b| !b.is_empty())?; crate::bots::api::chat_thread(hub, &b).await }
/// The thread a spoken name means: Bub, or a thread's title (always.rs `resolve`).
async fn route_to(hub: &Arc<Hub>, name: &str) -> Option<String> {
    let mut ts: Vec<(String, String)> = { let m = hub.model().await; m.threads.iter().filter(|(_, t)| !t.deleted && !t.archived && !t.title.trim().is_empty()).map(|(id, t)| (id.clone(), t.title.clone())).collect() };
    if let Some(b) = bub_thread(hub).await { ts.retain(|(id, _)| *id != b); ts.push((b, "Bub".into())) }
    super::always::resolve(name, &ts).map(str::to_string)
}
/// What the machine with always-on's microphone cannot see, for Settings ("lock", "call"; page.rs).
async fn blind(hub: &Hub, what: &str) { if hub.info_now()[page::BLIND].as_str().unwrap_or("") != what { hub.set_info(page::BLIND, what).await; } }
/// Registers `bots.voice` and `/voice/in`, and starts the resident recognizer's keeper (before `settings::start`, which then leaves `bots.voice` alone).
pub fn start(hub: &Arc<Hub>) -> Arc<Voice> { resident::start(hub); let v = Arc::new(Voice::default()); let _ = hub.voice_service.set(v.clone()); hub.register_rpc(Arc::new(VoiceRpc(v.clone()))); hub.register_http(Arc::new(VoiceIn(v.clone()))); v }

#[cfg(test)]
mod tests;
