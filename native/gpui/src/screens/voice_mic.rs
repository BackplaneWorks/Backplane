//! This machine's microphone for a hub on another machine (docs/voice.md, "Another machine"): `backplane-voice record` gives 16 kHz mono s16le on stdout, and it goes in order, in about
//! 200 ms pieces (more when the line is slow: voice_up.rs), to the address the hub named (`POST /voice/in?s=<key>`, the last with `&end=1`). A hub on this machine hears the microphone itself, so none of this runs.
use super::voice_up::{self, To};
use crate::{hub::Command as Hub, screens::settings::Secret, Backplane as Win};
use gpui::Context;
use serde_json::Value;
use std::{process::{Child, Command, Stdio}, sync::mpsc, time::Duration};

type Stop = Box<dyn FnOnce() + Send>;
/// `ended`: the person stopped; the hub is told (`stop`) by the upload, once the sound before it has arrived.
pub struct Upload { child: Child, path: mpsc::Sender<String>, stop: mpsc::Sender<Stop>, pub ended: bool }

/// A hub reached on this machine records its own microphone.
pub fn hub_here(url: &str) -> bool { let h = url.split("//").nth(1).unwrap_or(url); let h = h.rsplit_once(':').map_or(h, |(a, _)| a); matches!(h, "127.0.0.1" | "localhost" | "[::1]") }
fn helper() -> Option<std::path::PathBuf> { std::env::var_os("BACKPLANE_VOICE_BIN").map(Into::into).or_else(|| { let b = std::env::current_exe().ok()?.parent()?.join(format!("backplane-voice{}", std::env::consts::EXE_SUFFIX)); b.exists().then_some(b) }) }
impl Win {
    /// Starts this machine's recorder when the hub is elsewhere: what is heard before the address comes waits for it. False: the hub records.
    pub fn voice_mic_begin(&mut self, thread: &str, cx: &mut Context<Self>) -> bool {
        let Some(t) = self.screens.attacher.target.clone() else { return false };
        if hub_here(&format!("ws://{}", t.addr)) { return false }
        let Some(bin) = helper() else { return false };
        let mut cmd = Command::new(bin);
        crate::launch::no_window(&mut cmd);
        let Ok(mut child) = cmd.args(["record", "--rate", "16000"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return false };
        let Some(out) = child.stdout.take() else { return false };
        let (tx, rx) = mpsc::channel::<String>(); let (stop, stops) = mpsc::channel::<Stop>(); let (lost_tx, lost_rx) = async_channel::bounded::<()>(1);
        let to = To::new(t.addr.clone(), t.token.clone());
        std::thread::spawn(move || {
            let tell = || if let Ok(f) = stops.try_recv() { f() };
            // the loss first: the hub's answer to the stop sends a message held to talk
            if voice_up::run(out, &to, rx, &tell) > 0 { let _ = lost_tx.try_send(()); } tell();
        });
        let thread = thread.to_string();
        cx.spawn(async move |w, cx| { if lost_rx.recv().await.is_ok() { let _ = w.update(cx, |w, cx| w.voice_lost(&thread, cx)); } }).detach();
        *self.voice_upload() = Some(Upload { child, path: tx, stop, ended: false }); true
    }
    /// The hub's start reply: where the audio goes.
    pub fn voice_mic_send(&mut self, path: &str) { if let Some(u) = self.voice_upload() { let _ = u.path.send(path.to_string()); } }
    /// The person stopped (`p`: the request that says so). A hub that records itself hears it now. This machine's recorder ends, and its upload tells the hub when what was said
    /// before has arrived: told at once, the hub closes the sound a few seconds later and a slow line loses the rest.
    pub fn voice_mic_end(&mut self, p: Value) {
        let tx = self.tx.clone(); let tell: Stop = Box::new(move || { let _ = tx.try_send(Hub::Rpc("bots.voice".into(), Secret(p), "voice")); });
        let Some(u) = self.voice_upload() else { return tell() };
        if std::mem::replace(&mut u.ended, true) { return }
        let gone = u.stop.send(tell); drop(u.child.stdin.take());
        if let Err(mpsc::SendError(tell)) = gone { tell() }
    }
    /// The session is over.
    pub fn voice_mic_stop(&mut self) { if let Some(mut u) = self.voice_upload().take() { drop(u.child.stdin.take()); std::thread::spawn(move || { std::thread::sleep(Duration::from_secs(2)); let _ = u.child.kill(); let _ = u.child.wait(); }); } }
}

