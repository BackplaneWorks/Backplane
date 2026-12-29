//! This machine's microphone for a hub on another machine (docs/voice.md, "Another machine"): `backplane-voice record` gives 16 kHz mono s16le on stdout, and it goes in order, in about
//! 200 ms pieces (more when the line is slow: voice_up.rs), to the address the hub named (`POST /voice/in?s=<key>`, the last with `&end=1`). A hub on this machine hears the microphone itself, so none of this runs.
use super::voice_up::{self, To};
use crate::{hub::Command as Hub, screens::settings::Secret, Backplane as Win};
use gpui::Context;
use serde_json::{json, Value};
use std::{process::{Child, Command, Stdio}, sync::{atomic::{AtomicU64, Ordering::Relaxed}, mpsc, Arc, Mutex}, time::Duration};

type Stop = Box<dyn FnOnce() + Send>;
/// The recorder: the microphone is open while it runs. Whoever is first ends it: the person, the hub, the upload that gets nothing through, or the window that goes away.
#[derive(Clone)]
struct Mic(Arc<Mutex<Option<Child>>>);
impl Mic {
    /// Its stdin ends, which ends it; one that does not listen is killed 2 s later.
    fn off(&self) {
        let Some(mut c) = self.0.lock().unwrap().take() else { return };
        drop(c.stdin.take()); std::thread::spawn(move || { std::thread::sleep(Duration::from_secs(2)); let _ = c.kill(); let _ = c.wait(); });
    }
}
/// Uploads that have ended, and what they lost is known.
#[cfg(test)] static OVER: AtomicU64 = AtomicU64::new(0);
enum Said { /** nothing got through for a while: the microphone is off */ Deaf, /** the upload is over, and so much of it never arrived */ Over(usize) }
/// `ended`: the microphone was stopped; the hub is told (`stop`) by the upload, once the sound before it has arrived.
pub struct Upload { n: u64, mic: Mic, path: mpsc::Sender<String>, stop: mpsc::Sender<Stop>, pub ended: bool, pub thread: String, pub always: bool }
impl Drop for Upload { fn drop(&mut self) { self.mic.off() } }

/// A hub reached on this machine records its own microphone.
pub fn hub_here(url: &str) -> bool { let h = url.split("//").nth(1).unwrap_or(url); let h = h.rsplit_once(':').map_or(h, |(a, _)| a); matches!(h, "127.0.0.1" | "localhost" | "[::1]") }
fn helper() -> Option<std::path::PathBuf> { std::env::var_os("BACKPLANE_VOICE_BIN").map(Into::into).or_else(|| { let b = std::env::current_exe().ok()?.parent()?.join(format!("backplane-voice{}", std::env::consts::EXE_SUFFIX)); b.exists().then_some(b) }) }
impl Win {
    /// This window records with its own machine's microphone: the hub is on another one.
    pub fn voice_mic_here(&self) -> bool { self.screens.attacher.target.as_ref().is_some_and(|t| !hub_here(&format!("ws://{}", t.addr))) && helper().is_some() }
    /// Starts this machine's recorder when the hub is elsewhere: what is heard before the address comes waits for it. False: the hub records.
    pub fn voice_mic_begin(&mut self, thread: &str, always: bool, cx: &mut Context<Self>) -> bool {
        let Some(t) = self.screens.attacher.target.clone() else { return false };
        if hub_here(&format!("ws://{}", t.addr)) { return false }
        let Some(bin) = helper() else { return false };
        let mut cmd = Command::new(bin);
        crate::launch::no_window(&mut cmd);
        let Ok(mut child) = cmd.args(["record", "--rate", "16000"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return false };
        let Some(out) = child.stdout.take() else { return false };
        let (tx, rx) = mpsc::channel::<String>(); let (stop, stops) = mpsc::channel::<Stop>(); let (say, said) = async_channel::unbounded::<Said>();
        let to = To::new(t.addr.clone(), t.token.clone()); let mic = Mic(Arc::new(Mutex::new(Some(child)))); let m = mic.clone();
        std::thread::spawn(move || {
            let tell = || if let Ok(f) = stops.try_recv() { f() };
            let lost = voice_up::run(out, &to, rx, &tell, || { m.off(); let _ = say.try_send(Said::Deaf); });
            m.off(); // the hub takes no more: nobody listens to this microphone
            // the loss first: the hub's answer to the stop sends a message held to talk
            let _ = say.try_send(Said::Over(lost)); tell();
        });
        static N: AtomicU64 = AtomicU64::new(0); let n = N.fetch_add(1, Relaxed);
        let of = thread.to_string();
        cx.spawn(async move |w, cx| { while let Ok(s) = said.recv().await { if w.update(cx, |w, cx| w.voice_mic_said(n, &of, s, cx)).is_err() { return } } }).detach();
        *self.voice_upload() = Some(Upload { n, mic, path: tx, stop, ended: false, thread: thread.to_string(), always }); true
    }
    /// What upload `n` says, which may be over for this window already, or followed by the next one: that one goes on.
    fn voice_mic_said(&mut self, n: u64, thread: &str, s: Said, cx: &mut Context<Self>) {
        let (mine, other) = self.voice_upload().as_ref().map_or((false, false), |u| (u.n == n && !u.ended, u.n != n));
        if let Said::Over(1..) = s { self.voice_lost(thread, !other, cx) }
        #[cfg(test)] if let Said::Over(_) = s { OVER.fetch_add(1, Relaxed); }
        if mine && !matches!(s, Said::Over(0)) { self.voice_mic_end(json!({"op": "stop", "thread": thread})); self.voice_finishing(thread); cx.notify() }
    }
    /// The hub's start reply: where the audio goes.
    pub fn voice_mic_send(&mut self, path: &str) { if let Some(u) = self.voice_upload() { let _ = u.path.send(path.to_string()); } }
    /// The microphone goes off. `p`: the request that tells the hub (null: it knows). A hub that records itself hears it now. This machine's recorder ends at once, and its upload tells
    /// the hub when what was said before has arrived: told at once, the hub closes the sound a few seconds later and a slow line loses the rest.
    pub fn voice_mic_end(&mut self, p: Value) {
        let tx = self.tx.clone(); let tell: Stop = Box::new(move || { if !p.is_null() { let _ = tx.try_send(Hub::Rpc("bots.voice".into(), Secret(p), "voice")); } });
        let Some(u) = self.voice_upload() else { return tell() };
        if std::mem::replace(&mut u.ended, true) { return }
        let gone = u.stop.send(tell); u.mic.off();
        if let Err(mpsc::SendError(tell)) = gone { tell() }
    }
    /// The session is over.
    pub fn voice_mic_stop(&mut self) { *self.voice_upload() = None }
    /// The connection to the hub is gone, and the session with it (the hub ends it when its client goes): the microphone is off, and what was still on its way is said to be lost.
    pub fn voice_mic_down(&mut self, cx: &mut Context<Self>) {
        let here = self.voice_mic_here(); let u = self.voice_upload().take();
        let v = &mut self.screens.voice; if v.always && (here || u.is_some()) { (v.always, v.always_live) = (false, false) } // connected again, the hub says whether it is wanted
        let Some(u) = u else { return }; let thread = u.thread.clone(); drop(u); let v = &mut self.screens.voice;
        if let Some(v) = v.views.get_mut(&thread) { v["on"] = json!(false) }
        self.voice_lost(&thread, true, cx);
    }
}

#[cfg(target_os = "linux")] // windows that draw nowhere are the Linux client's
#[cfg(test)]
mod tests {
    //! Every way dictation ends or is stopped, in a real window that draws nowhere: this machine's recorder is a script (no microphone), the hub a socket that answers as told.
    use super::OVER;
    use crate::{hub, screens::{attach::Target, size_matrix::child, voice_pause::LOOKS}, Backplane};
    use core::prelude::v1::test;
    use gpui::*;
    use serde_json::json;
    use std::{io::{Read, Write}, path::Path, time::{Duration, Instant}};

    /// Sound until its stdin ends; `deaf` in its folder: also after that.
    const RECORDER: &str = r#"#!/bin/sh
here=$(dirname "$0"); echo $$ > "$here/pid"
if [ -e "$here/deaf" ]; then while :; do head -c 6400 /dev/zero || exit; sleep 0.2; done; fi
(while :; do head -c 6400 /dev/zero || exit; sleep 0.2; done) & b=$!
cat > /dev/null; kill $b
"#;
    /// The recorder runs. One that has ended is a zombie (Z) until its parent looks, and for a moment X while it is cleared away.
    fn on(d: &Path) -> bool { let Ok(p) = std::fs::read_to_string(d.join("pid")) else { return false }; std::fs::read_to_string(format!("/proc/{}/stat", p.trim())).is_ok_and(|s| ![") Z ", ") X ", ") x "].iter().any(|e| s.contains(e))) }

    /// Only a fault waits this long, however slow the machine: a microphone that stays on stays on for good.
    const STUCK: Duration = Duration::from_secs(120);

    fn recorder(home: &Path) -> std::path::PathBuf {
        let bin = home.join("bin"); std::fs::create_dir_all(&bin).unwrap(); let f = bin.join("rec");
        crate::tmp::exe(&f, RECORDER); f
    }

    const CASES: &[&str] = &["always off in Settings", "stopped in another window", "always on stopped in another window", "the mic pressed again", "always on muted", "another thread opened",
        "the hub ended the session", "the hub takes no more", "the hub does not answer", "the connection is lost", "the hub restarts", "the window is closed", "a recorder that does not listen",
        "hold to talk let go", "the helper stopped with an error", "the hub refuses the start", "the session ends while a request hangs", "the app quits"];
    /// "hang": the request has arrived.
    static HANGS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// A hub for `POST /voice/in`: `st` for every request, none at all when empty; "hang": an answer that never ends, so the upload waits in that request for good.
    fn stand_in(st: &'static str) -> String {
        let l = std::net::TcpListener::bind("127.0.0.2:0").unwrap(); let a = l.local_addr().unwrap().to_string();
        std::thread::spawn(move || for c in l.incoming() { let Ok(mut c) = c else { return }; if st.is_empty() { continue } std::thread::spawn(move || {
            let (mut h, mut b) = (vec![], [0u8; 1]); while !h.ends_with(b"\r\n\r\n") { if c.read(&mut b).unwrap_or(0) == 0 { return } h.push(b[0]) }
            let n = String::from_utf8(h).unwrap().split("Content-Length: ").nth(1).unwrap().split('\r').next().unwrap().parse().unwrap(); let mut b = vec![0u8; n]; let _ = c.read_exact(&mut b);
            if st == "hang" { HANGS.store(true, std::sync::atomic::Ordering::SeqCst); while c.write_all(b"H").is_ok() { std::thread::sleep(Duration::from_secs(5)) } return }
            let _ = write!(c, "HTTP/1.1 {st}\r\nContent-Length: 2\r\n\r\nok");
        }); });
        a
    }

    #[test] fn the_microphone_goes_off_however_dictation_ends() {
        let tmp = crate::tmp::dir("mic-off");
        let kids: Vec<_> = CASES.iter().enumerate().map(|(i, case)| {
            let home = tmp.join(format!("h{i}")); let f = recorder(&home); let bin = home.join("bin");
            if case.contains("does not listen") { std::fs::write(bin.join("deaf"), "").unwrap() }
            (case, child("screens::voice_mic::tests::one_ending", &home).env("BP_MIC_CASE", case).env("BACKPLANE_VOICE_BIN", &f).env("BACKPLANE_PAUSE_SEEN", home.join("seen")).spawn().unwrap())
        }).collect();
        let bad: Vec<String> = kids.into_iter().filter_map(|(case, k)| { let o = k.wait_with_output().unwrap(); let e = String::from_utf8_lossy(&o.stderr).lines().filter(|l| !l.starts_with("GPUI_")).collect::<Vec<_>>().join("\n");
            let bin = tmp.join(format!("h{}", CASES.iter().position(|c| c == case).unwrap())).join("bin");
            let t0 = Instant::now(); let left = loop { if !on(&bin) { break false } if t0.elapsed() > STUCK { break true } std::thread::sleep(Duration::from_millis(50)) }; // the app is gone: the recorder must be too
            let said = String::from_utf8_lossy(&o.stdout).contains("MIC OFF");
            (left || !o.status.success() || !said).then(|| format!("{case}: {}, the recorder {}, the case {} {e}", o.status, if left { "runs" } else { "is gone" }, if said { "went to its end" } else { "did not get to its end" })) }).collect();
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    #[test] #[ignore = "one case of the_microphone_goes_off_however_dictation_ends, which runs it"]
    fn one_ending() {
        let case = std::env::var("BP_MIC_CASE").unwrap(); let bin = Path::new(&std::env::var("BACKPLANE_VOICE_BIN").unwrap()).parent().unwrap().to_path_buf();
        in_a_window(async move |window, cx| {
                let timers = cx.background_executor().clone(); let wait = |ms| timers.timer(Duration::from_millis(ms));
                let addr = stand_in(match case.as_str() { "the hub takes no more" => "409 Conflict", "the hub does not answer" => "", "the session ends while a request hangs" => "hang", _ => "200 OK" });
                let always = case.contains("lways on") || case.starts_with("always off");
                let frame = |f: serde_json::Value| move |a: &mut Backplane, _: &mut Window, cx: &mut Context<Backplane>| a.voice_frame(f, cx);
                window.update(cx, |a, _, cx| {
                    a.screens.attacher.target = Some(Target { addr, token: "t".into(), tls: false });
                    if always { a.voice_always_start(cx) } else if case.starts_with("hold") { a.voice_down(cx) } else { a.voice_press(cx) }
                }).unwrap();
                window.update(cx, frame(json!({"ev": "view", "thread": "t1", "view": {"on": true, "always": {"on": always}}}))).unwrap();
                let ran = || std::fs::read_to_string(bin.join("pid")).is_ok_and(|p| p.ends_with('\n')); // refused at once it may be over already
                let t0 = Instant::now(); while !ran() { assert!(t0.elapsed() < STUCK, "the recorder runs"); wait(50).await }
                let t0 = Instant::now();
                if case != "the hub refuses the start" { window.update(cx, frame(json!({"ev": "audio", "thread": "t1", "path": "/voice/in?s=k"}))).unwrap(); }
                if !case.starts_with("the hub takes") && !case.starts_with("the hub does") { wait(700).await; assert!(on(&bin), "it goes on until it is stopped") }
                if case.ends_with("hangs") { while !HANGS.load(std::sync::atomic::Ordering::SeqCst) { assert!(t0.elapsed() < STUCK, "a request comes"); wait(50).await } }
                match case.as_str() {
                    "always off in Settings" => window.update(cx, frame(json!({"ev": "always", "want": false}))).unwrap(),
                    "stopped in another window" | "always on stopped in another window" => window.update(cx, frame(json!({"ev": "stop", "thread": "t1"}))).unwrap(),
                    "the mic pressed again" | "a recorder that does not listen" => window.update(cx, |a, _, cx| a.voice_press(cx)).unwrap(),
                    "always on muted" => window.update(cx, |a, _, cx| a.voice_always_toggle(cx)).unwrap(),
                    "another thread opened" => window.update(cx, |a, _, cx| a.voice_leave("t1", "t2", cx)).unwrap(),
                    "hold to talk let go" => window.update(cx, |a, _, cx| a.voice_up(cx)).unwrap(),
                    "the helper stopped with an error" | "the hub refuses the start" => window.update(cx, frame(json!({"ev": "view", "thread": "t1", "view": {"on": false, "bad": true, "note": "no"}}))).unwrap(),
                    "the app quits" => { println!("MIC OFF: seen from outside"); std::process::exit(0) }
                    "the hub ended the session" | "the session ends while a request hangs" => window.update(cx, frame(json!({"ev": "view", "thread": "t1", "view": {"on": false}}))).unwrap(),
                    "the connection is lost" => window.update(cx, |a, _, cx| a.receive(hub::Event::Error("gone".into()), cx)).unwrap(),
                    "the hub restarts" => window.update(cx, |a, _, cx| a.receive(hub::Event::Status("Hub is opening its log…".into()), cx)).unwrap(),
                    "the window is closed" => window.update(cx, |_, w, _| w.remove_window()).unwrap(),
                    _ => {}
                }
                while on(&bin) { if t0.elapsed() > STUCK { eprintln!("the microphone is still on after {:?}", t0.elapsed()); std::process::exit(3) } wait(50).await }
                // what was lost is said, and a new press starts (it does not stop what is not there)
                if matches!(case.as_str(), "the connection is lost" | "the hub restarts") {
                    window.update(cx, |a, _, _| { let v = &a.screens.voice.views["t1"]; assert!(v["on"] == false && v["bad"] == true && v["note"].as_str().unwrap().contains("did not arrive whole"), "{v}") }).unwrap();
                }
                println!("MIC OFF {:?}", t0.elapsed()); std::process::exit(0);
        });
    }
    /// Runs `f` with the app's real window, that draws nowhere.
    fn in_a_window(f: impl AsyncFnOnce(WindowHandle<Backplane>, &mut AsyncApp) + 'static) {
        gpui::enable_headless_windows();
        Application::headless().with_assets(crate::art::Assets).run(move |cx| {
            crate::art::load_fonts(cx);
            let window = cx.open_window(WindowOptions::default(), |window, cx| cx.new(|cx| {
                let config = hub::Config { hub: String::new(), token_file: Path::new(&std::env::var("HOME").unwrap()).join("token"), unpaired: true, paired: false, pending: false,
                    launched: false, swatches: false, gallery: false, fonts: false, pair_link: None, theme: None, exit_after: None, script: None, solid_demo: None };
                let mut a = Backplane::new(window, cx, config, Instant::now()); (a.pair, a.usable) = (None, true); a.selected = "t1".into(); a.status = "Connected".into(); a
            })).unwrap();
            cx.spawn(async move |cx| f(window, cx).await).detach();
        });
    }

    /// Always-on with this window's recorder, step by step. `see`: what this machine shows from here on (`|`: a new line); `off`: the first look after that ends the recorder; `stays`:
    /// the looks after that change nothing; `over`: the hub says the session has ended, and nothing was lost.
    const PAUSES: &[(&str, &str)] = &[
        ("the screen is locked", "see; start; on; see locked; off; over; stays off; see; on"),
        ("another app uses the microphone", "see; start; on; see app Zoom; off; over; stays off; see; on"),
        ("in the background, when that is set", "see; away; start; focus 1; on; focus 0; off; over; stays off; focus 1; on"),
        ("in the background, when it is not set", "see; start; focus 1; on; focus 0; stays on"),
        ("an app that may", "see; may zoom; start; on; see app Zoom; stays on"),
        ("on again only when all are over", "see; start; on; see locked|app Zoom; off; over; see app Zoom; stays off; see locked; stays off; see; on"),
        ("the hub is slow to end it", "see; start; on; see locked; off; see; stays off; over; on"),
        ("locked before it starts", "see locked; start; stays off; see; on"),
        ("switched off in Settings meanwhile", "see; start; on; see locked; off; over; unwanted; see; stays off"),
        ("muted meanwhile", "see; start; on; see locked; off; over; mute; see; stays off"),
        ("the connection is lost meanwhile", "see; start; on; see locked; off; over; lost; back; stays off; see; on"),
        ("back at once, and it is locked", "see; start; on; see locked; lost; off; back; stays off; see; on"),
        ("not wanted any more after a lost connection", "see; start; on; see locked; off; over; lost; see; stays off; unwanted; back unwanted; stays off"),
        ("asked for without a connection", "see; lost; start; stays off; back; on"),
        ("text typed before it starts", "typed see; see; start; on; said see"),
        ("text typed while it waits for the screen", "typed see; see locked; start; stays off; typed see this; see; on; said see this"),
        ("the lock cannot be seen", "see unseen lock; start; on; stays on; blind lock"),
        ("locked, then the look hangs", "see; start; on; see locked; off; over; see hangs lock; stays off; blind ; see hangs lock|hangs call; stays off; see; on"),
        ("another app, then the look hangs", "see; start; on; see app Zoom; off; over; see hangs call; stays off; blind ; see; on"),
        ("free, then the look hangs", "see; start; on; see hangs lock|hangs call; stays on; blind ; see locked|hangs call; off"),
        ("the look hangs from the start", "see hangs lock|hangs call; start; stays off; blind ; see hangs call; stays off; see hangs lock; on"),
        ("only the lock hangs from the start", "see hangs lock; start; stays off; see; on"),
    ];
    #[test] fn always_on_pauses_for_what_happens_on_this_machine() {
        let tmp = crate::tmp::dir("mic-pause");
        let kids: Vec<_> = PAUSES.iter().enumerate().map(|(i, (name, _))| { let home = tmp.join(format!("h{i}")); let f = recorder(&home);
            (name, child("screens::voice_mic::tests::one_pause", &home).env("BP_MIC_CASE", i.to_string()).env("BACKPLANE_VOICE_BIN", &f).env("BACKPLANE_PAUSE_SEEN", home.join("seen")).spawn().unwrap()) }).collect();
        let bad: Vec<String> = kids.into_iter().filter_map(|(name, k)| { let o = k.wait_with_output().unwrap(); let e = String::from_utf8_lossy(&o.stderr).lines().filter(|l| !l.starts_with("GPUI_")).collect::<Vec<_>>().join("\n");
            (!o.status.success() || !String::from_utf8_lossy(&o.stdout).contains("ALL STEPS")).then(|| format!("{name}: {} {e}", o.status)) }).collect();
        assert!(bad.is_empty(), "{} of {}:\n{}", bad.len(), PAUSES.len(), bad.join("\n"));
    }
    #[test] #[ignore = "one case of always_on_pauses_for_what_happens_on_this_machine, which runs it"]
    fn one_pause() {
        let (_, steps) = PAUSES[std::env::var("BP_MIC_CASE").unwrap().parse::<usize>().unwrap()]; let seen = std::env::var("BACKPLANE_PAUSE_SEEN").unwrap(); let bin = Path::new(&std::env::var("BACKPLANE_VOICE_BIN").unwrap()).parent().unwrap().to_path_buf();
        in_a_window(async move |window, cx| {
            let timers = cx.background_executor().clone(); let wait = |ms| timers.timer(Duration::from_millis(ms)); let addr = stand_in("200 OK");
            window.update(cx, |a, _, _| a.screens.attacher.target = Some(Target { addr, token: "t".into(), tls: false })).unwrap();
            let frame = |f: serde_json::Value| move |a: &mut Backplane, _: &mut Window, cx: &mut Context<Backplane>| a.voice_frame(f, cx);
            let always = |want: bool, running: bool, away: bool, ignore: &str| frame(json!({"ev": "always", "want": want, "running": running, "pause": {"lock": true, "call": true, "away": away, "ignore": [ignore]}}));
            use std::sync::atomic::Ordering::SeqCst; let mut ons = 0; let (tx, mut asked) = tokio::sync::mpsc::channel(256); window.update(cx, |a, _, _| a.tx = tx).unwrap();
            // a look that was under way may have seen what was before: the second one from here on has seen what is now. Always-on that is off looks no more
            let looked = async |cx: &mut AsyncApp, step: &str| { let (n, t0) = (LOOKS.load(SeqCst), Instant::now());
                while LOOKS.load(SeqCst) < n + 2 && window.update(cx, |a, _, _| a.screens.voice.always).unwrap() { assert!(t0.elapsed() < STUCK, "`{step}` in `{steps}`: nobody looks"); wait(20).await }
                window.update(cx, |a, _, cx| { if !a.screens.voice.always { a.voice_look(cx) } a.voice_upload().as_ref().is_some_and(|u| !u.ended) }).unwrap() };
            for step in steps.split("; ") {
                let t0 = Instant::now(); let (what, of) = step.split_once(' ').unwrap_or((step, ""));
                match (what, of) {
                    ("see", _) => { let f = format!("{seen}.new"); std::fs::write(&f, of.replace('|', "\n") + "\n").unwrap(); std::fs::rename(&f, &seen).unwrap() }
                    ("start", _) => window.update(cx, |a, _, cx| a.voice_always_start(cx)).unwrap(),
                    ("away", _) => window.update(cx, always(true, true, true, "")).unwrap(), ("may", _) => window.update(cx, always(true, true, false, of)).unwrap(),
                    ("focus", _) => window.update(cx, |a, _, _| a.voice_watch(of == "1")).unwrap(),
                    ("mute", _) => window.update(cx, |a, _, cx| a.voice_always_toggle(cx)).unwrap(),
                    ("unwanted", _) => window.update(cx, always(false, false, false, "")).unwrap(),
                    ("lost", _) => window.update(cx, |a, _, cx| a.receive(hub::Event::Error("gone".into()), cx)).unwrap(),
                    ("back", _) => { window.update(cx, |a, _, cx| a.receive(hub::Event::Status("Connected".into()), cx)).unwrap(); window.update(cx, always(of.is_empty(), false, false, "")).unwrap() }
                    ("over", _) => {
                        window.update(cx, frame(json!({"ev": "view", "thread": "t1", "view": {"on": false, "always": {"on": false}}}))).unwrap();
                        while OVER.load(SeqCst) < ons { assert!(t0.elapsed() < STUCK, "`{step}` in `{steps}`: the upload does not end"); wait(20).await }
                        window.update(cx, |a, _, _| { let v = &a.screens.voice.views["t1"]; assert!(v["bad"] != true && v["note"].is_null(), "a pause is no loss: {v}") }).unwrap()
                    }
                    ("on", _) => {
                        while !on(&bin) { assert!(t0.elapsed() < STUCK, "`{step}` in `{steps}`: the microphone did not go on"); wait(20).await } ons += 1;
                        window.update(cx, frame(json!({"ev": "view", "thread": "t1", "view": {"on": true, "always": {"on": true, "paused": ""}}}))).unwrap();
                        window.update(cx, frame(json!({"ev": "audio", "thread": "t1", "path": "/voice/in?s=k"}))).unwrap(); wait(500).await
                    }
                    ("off", _) => { assert!(!looked(cx, step).await, "`{step}` in `{steps}`: looked, and it goes on"); while on(&bin) { assert!(t0.elapsed() < STUCK, "`{step}` in `{steps}`: the microphone is still on"); wait(20).await } }
                    ("stays", _) => for _ in 0..3 { assert_eq!((looked(cx, step).await, on(&bin)), (of == "on", of == "on"), "`{step}` in `{steps}`") },
                    ("typed", _) => window.update(cx, |a, _, cx| a.input.update(cx, |i, cx| i.set(of.into(), cx))).unwrap(),
                    // what the hub is told is in the draft, and where the caret is
                    ("said", _) => { let mut starts = vec![]; while let Ok(c) = asked.try_recv() { if let hub::Command::Rpc(m, p, _) = c { if m == "bots.voice" && p.0["op"] == "start" { starts.push((p.0["draft"].clone(), p.0["caret"].clone())) } } }
                        assert_eq!(starts, [(json!(of), json!(of.chars().count()))], "`{step}` in `{steps}`") }
                    ("blind", _) => window.update(cx, |a, _, _| assert_eq!(a.screens.voice.always_blind, of)).unwrap(),
                    _ => panic!("no such step: {step}"),
                }
            }
            println!("ALL STEPS"); std::process::exit(0);
        });
    }

    #[test] fn hold_to_talk_respects_auto_send_in_composer() {
        let tmp = crate::tmp::dir("mic-autosend");
        let o = child("screens::voice_mic::tests::one_hold_auto_send", &tmp).output().unwrap();
        let e = String::from_utf8_lossy(&o.stderr);
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(o.status.success() && out.contains("HOLD AUTO_SEND OK"), "status={} out={out} err={e}", o.status);
    }

    #[test] #[ignore = "run by hold_to_talk_respects_auto_send_in_composer"]
    fn one_hold_auto_send() {
        in_a_window(async move |window, cx| {
            let timers = cx.background_executor().clone();
            let frame = |f: serde_json::Value| move |a: &mut Backplane, _: &mut Window, cx: &mut Context<Backplane>| a.voice_frame(f, cx);

            // Case 1: auto_send=false -> hold-to-talk release stops dictation and leaves text in composer without sending.
            window.update(cx, |a, _, cx| {
                a.voice_down(cx);
            }).unwrap();
            window.update(cx, frame(json!({"ev": "view", "thread": "t1", "view": {"on": true, "auto_send": false}}))).unwrap();
            window.update(cx, frame(json!({"ev": "edit", "thread": "t1", "del": 0, "ins": "Keep in composer.", "adv": 17, "to": 17, "cut": 0, "seq": 1}))).unwrap();
            timers.timer(super::super::voice::PRESS_HOLD + Duration::from_millis(50)).await;
            window.update(cx, |a, _, cx| { a.voice_up(cx); }).unwrap();
            window.update(cx, frame(json!({"ev": "view", "thread": "t1", "view": {"on": false, "auto_send": false}}))).unwrap();
            window.update(cx, |a, _, cx| {
                assert_eq!(a.input.read(cx).content.as_str(), "Keep in composer.");
                assert!(a.screens.voice.recent.is_none(), "must not send when auto_send=false");
                a.input.update(cx, |i, cx| i.set(String::new(), cx));
                a.drafts.remove("t1");
            }).unwrap();

            // Case 2: auto_send=true -> hold-to-talk release sends the dictated draft and empties the composer.
            window.update(cx, |a, _, cx| {
                a.voice_down(cx);
            }).unwrap();
            window.update(cx, frame(json!({"ev": "view", "thread": "t1", "view": {"on": true, "auto_send": true}}))).unwrap();
            window.update(cx, frame(json!({"ev": "edit", "thread": "t1", "del": 0, "ins": "Send on release.", "adv": 16, "to": 16, "cut": 0, "seq": 1}))).unwrap();
            timers.timer(super::super::voice::PRESS_HOLD + Duration::from_millis(50)).await;
            window.update(cx, |a, _, cx| { a.voice_up(cx); }).unwrap();
            window.update(cx, frame(json!({"ev": "view", "thread": "t1", "view": {"on": false, "auto_send": true}}))).unwrap();
            window.update(cx, |a, _, cx| {
                assert_eq!(a.input.read(cx).content.as_str(), "");
                assert_eq!(a.screens.voice.recent.as_ref().map(|r| r.2.as_str()), Some("Send on release."));
            }).unwrap();

            println!("HOLD AUTO_SEND OK");
            std::process::exit(0);
        });
    }
}
