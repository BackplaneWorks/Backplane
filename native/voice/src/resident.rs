//! The resident recognizer: `serve` loads the model once and decodes for every
//! `live` and `file` that names its socket (`--server`), so a session starts
//! without the second it takes to build the recognizer. One process, one
//! recognizer, decodes one at a time.
//!
//! On the socket, a client writes `bpv1 <model>\n` and reads `ok\n` (or
//! `no <why>\n`); then each decode is a frame: the sample count (u32 LE) and
//! the samples (f32 LE), answered by the length (u32 LE) and sherpa-onnx's
//! JSON. The server ends when its stdin ends (the hub that started it went
//! away) or when a line `stop` comes.

use crate::args::Args;
use crate::local::{self, Word};
#[cfg_attr(not(unix), allow(unused_imports))]
use crate::out::{fail, log};
use crate::session::Decoder;
use crate::sherpa::{Api, Recognizer};
use std::path::Path;
use std::sync::Arc;

pub const THREADS: i32 = 4;
#[cfg(unix)]
const HELLO: &str = "bpv1";
/// 20 s is the longest segment; a frame well over that is not ours.
#[cfg(unix)]
const MAX_SAMPLES: u32 = 16000 * 120;
/// A frame whose count has this bit is an end-of-turn question (turn.rs), not a decode.
#[cfg(unix)]
const TURN_BIT: u32 = 1 << 31;
/// A frame whose count has this bit asks for a speaker embedding (`{"emb": [...]}`).
#[cfg(unix)]
const VOICE_BIT: u32 = 1 << 30;

/// Gives freed heap back to the system: building the recognizer leaves about
/// 300 MB of parsing buffers behind (2026-11-10, Parakeet v2 int8).
pub fn trim() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        malloc_trim(0);
    }
}

/// This process's resident memory in kB (Linux; 0 elsewhere).
pub fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("VmRSS:")).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse().ok()))
        .unwrap_or(0)
}

/// What a session decodes with: the resident recognizer through its socket,
/// or one built here (no server, or it went away mid-session).
pub enum Rec {
    Here(Recognizer),
    #[cfg(unix)]
    There(Remote),
}

impl Decoder for Rec {
    fn decode(&mut self, samples: &[f32]) -> Vec<Word> {
        #[cfg(unix)]
        if let Rec::There(c) = self {
            match c.decode_json(samples) {
                Ok(j) => return words(&j),
                Err(e) => {
                    log(&format!("the resident recognizer failed ({e}); loading one here"));
                    match Recognizer::create(&c.api, &c.dir, &c.model, THREADS) {
                        Ok(r) => *self = Rec::Here(r),
                        Err(e) => {
                            log(&format!("could not load the local model ({e})"));
                            return vec![];
                        }
                    }
                }
            }
        }
        match self {
            Rec::Here(r) => r.decode(samples),
            #[cfg(unix)]
            Rec::There(_) => vec![],
        }
    }
    fn voice(&mut self, samples: &[f32]) -> Option<Vec<f32>> {
        #[cfg(unix)]
        if let Rec::There(c) = self {
            if let Ok(j) = c.voice_json(samples) { return serde_json::from_str::<serde_json::Value>(&j).ok().and_then(|v| v["emb"].as_array().map(|a| a.iter().filter_map(|x| x.as_f64().map(|f| f as f32)).collect())).filter(|v: &Vec<f32>| !v.is_empty()) }
        }
        local_voice(samples)
    }
    fn turn(&mut self, audio: &[f32]) -> Option<f32> {
        #[cfg(unix)]
        if let Rec::There(c) = self {
            if let Ok(j) = c.turn_json(audio) { return serde_json::from_str::<serde_json::Value>(&j).ok().and_then(|v| v["p"].as_f64()).map(|p| p as f32) }
        }
        local_turn(audio)
    }
}

#[cfg(unix)]
fn words(j: &str) -> Vec<Word> {
    match serde_json::from_str(j) {
        Ok(v) => local::words_of(&v),
        Err(e) => {
            log(&format!("decode failed: {e}"));
            vec![]
        }
    }
}

/// Where this process's own end-of-turn model comes from (set once, by `sherpa::engine`), and the model once loaded (None: there is none).
static TURN_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
static TURN_HERE: std::sync::Mutex<Option<Option<crate::turn::Turn>>> = std::sync::Mutex::new(None);
pub fn turn_from(dir: &Path) { let _ = TURN_DIR.set(dir.to_path_buf()); }
/// The model in `dir`, when it is there (runtime and pinned file).
pub fn load_turn(dir: &Path) -> Option<crate::turn::Turn> {
    if !local::turn_ok(dir) { return None }
    match crate::turn::Turn::load(&local::runtime_dir(dir).join(local::onnx_library()), &local::turn_path(dir)) { Ok(t) => Some(t), Err(e) => { log(&format!("end-of-turn model: {e}")); None } }
}
static SPK_HERE: std::sync::Mutex<Option<Option<crate::sherpa::Speaker>>> = std::sync::Mutex::new(None);
/// Whether this session tells each segment's voice (`live --speaker`: the speaker check is on); off, the speaker model is never loaded.
pub static SPEAKER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The speaker model in `dir`, when it is there.
pub fn load_speaker(api: &Arc<Api>, dir: &Path) -> Option<crate::sherpa::Speaker> {
    if !local::speaker_ok(dir) { return None }
    match crate::sherpa::Speaker::create(api, &local::speaker_path(dir)) { Ok(s) => Some(s), Err(e) => { log(&format!("speaker model: {e}")); None } }
}
fn local_voice(samples: &[f32]) -> Option<Vec<f32>> {
    let mut g = SPK_HERE.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() { *g = Some(TURN_DIR.get().and_then(|d| Api::load(d).ok().and_then(|api| load_speaker(&api, d)))) }
    g.as_ref()?.as_ref()?.embed(samples)
}
fn local_turn(audio: &[f32]) -> Option<f32> {
    let mut g = TURN_HERE.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() { *g = Some(TURN_DIR.get().and_then(|d| load_turn(d))) }
    g.as_ref()?.as_ref()?.predict(audio).ok()
}

/// The recognizer for model ID: the server's at SERVER when it answers for
/// that model, else built here. True when it is the server's.
pub fn recognizer(api: &Arc<Api>, dir: &Path, id: &str, server: &str) -> Result<(Rec, bool), String> {
    #[cfg(unix)]
    if !server.is_empty() {
        match Remote::connect(api, dir, id, server) {
            Ok(r) => return Ok((Rec::There(r), true)),
            Err(e) => log(&format!("no resident recognizer at {server} ({e}); loading one here")),
        }
    }
    let _ = server;
    Ok((Rec::Here(Recognizer::create(api, dir, id, THREADS)?), false))
}

#[cfg(unix)]
pub use unix::*;

#[cfg(unix)]
mod unix {
    use super::*;
    use crate::out::emit;
    use serde_json::json;
    use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Condvar, Mutex};
    use std::time::{Duration, Instant};

    pub struct Remote {
        s: UnixStream,
        pub(super) api: Arc<Api>,
        pub(super) dir: PathBuf,
        pub(super) model: String,
    }

    impl Remote {
        pub fn connect(api: &Arc<Api>, dir: &Path, model: &str, path: &str) -> Result<Remote, String> {
            // A server spawned on demand binds its socket within a few ms; retrying up to 1.5 s
            // costs 0 ms on the warm path and avoids spurious fallback under CPU load.
            let deadline = Instant::now() + Duration::from_millis(1500);
            let mut s = loop {
                match UnixStream::connect(path) {
                    Ok(s) => break s,
                    Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) && Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(15));
                    }
                    Err(e) => return Err(e.to_string()),
                }
            };
            // On a cold wake, the server binds first and replies `ok` once the model finishes loading (~1–2 s).
            s.set_read_timeout(Some(Duration::from_secs(15))).map_err(|e| e.to_string())?;
            s.write_all(format!("{HELLO} {model}\n").as_bytes()).map_err(|e| e.to_string())?;
            let mut line = String::new();
            BufReader::new(&mut s).read_line(&mut line).map_err(|e| e.to_string())?;
            if line.trim() != "ok" {
                return Err(if line.is_empty() { "it closed".into() } else { line.trim().to_string() });
            }
            // a decode waits behind another session's: 20 s of audio is well under a second
            s.set_read_timeout(Some(Duration::from_secs(30))).map_err(|e| e.to_string())?;
            Ok(Remote { s, api: api.clone(), dir: dir.to_path_buf(), model: model.to_string() })
        }

        pub fn decode_json(&mut self, samples: &[f32]) -> Result<String, String> { self.ask(samples, 0) }
        /// The end-of-turn model's answer from the server: `{"p": 0.93}`, or `{}` when it has none.
        pub fn turn_json(&mut self, audio: &[f32]) -> Result<String, String> { self.ask(audio, TURN_BIT) }
        pub fn voice_json(&mut self, samples: &[f32]) -> Result<String, String> { self.ask(samples, VOICE_BIT) }
        fn ask(&mut self, samples: &[f32], bit: u32) -> Result<String, String> {
            let mut b = Vec::with_capacity(4 + samples.len() * 4);
            b.extend_from_slice(&(samples.len() as u32 | bit).to_le_bytes());
            for x in samples {
                b.extend_from_slice(&x.to_le_bytes());
            }
            self.s.write_all(&b).map_err(|e| e.to_string())?;
            let mut n = [0u8; 4];
            self.s.read_exact(&mut n).map_err(|e| e.to_string())?;
            let mut j = vec![0u8; u32::from_le_bytes(n) as usize];
            self.s.read_exact(&mut j).map_err(|e| e.to_string())?;
            String::from_utf8(j).map_err(|e| e.to_string())
        }
    }

    enum LoadState {
        Loading,
        Ready(Arc<Mutex<Recognizer>>, Arc<Api>),
        Failed(String),
    }

    struct Shared {
        started: Instant,
        load: (Mutex<LoadState>, Condvar),
        turn: Mutex<Option<Option<crate::turn::Turn>>>,
        spk: Mutex<Option<Option<crate::sherpa::Speaker>>>,
        dir: PathBuf,
        model: String,
        active: AtomicUsize,
        last_ms: AtomicU64,
    }

    impl Shared {
        fn touch(&self) {
            self.last_ms.store(self.started.elapsed().as_millis() as u64, Ordering::SeqCst);
        }
        fn wait_ready(&self) -> Result<(Arc<Mutex<Recognizer>>, Arc<Api>), String> {
            let mut g = self.load.0.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                match &*g {
                    LoadState::Loading => g = self.load.1.wait(g).unwrap_or_else(|e| e.into_inner()),
                    LoadState::Ready(rec, api) => return Ok((rec.clone(), api.clone())),
                    LoadState::Failed(e) => return Err(e.clone()),
                }
            }
        }
    }

    struct ActiveGuard(&'static Shared);
    impl Drop for ActiveGuard {
        fn drop(&mut self) {
            self.0.touch();
            self.0.active.fetch_sub(1, Ordering::SeqCst);
        }
    }

    fn client(mut s: UnixStream, st: &'static Shared) {
        st.active.fetch_add(1, Ordering::SeqCst);
        st.touch();
        let _guard = ActiveGuard(st);
        let mut r = BufReader::new(match s.try_clone() {
            Ok(c) => c,
            Err(_) => return,
        });
        let mut hello = String::new();
        if r.read_line(&mut hello).is_err() {
            return;
        }
        let want = hello.trim().strip_prefix(HELLO).map(str::trim);
        if want != Some(st.model.as_str()) {
            let _ = s.write_all(format!("no this server has {}\n", st.model).as_bytes());
            return;
        }
        let (rec, api) = match st.wait_ready() {
            Ok(pair) => pair,
            Err(e) => {
                let _ = s.write_all(format!("no {e}\n").as_bytes());
                return;
            }
        };
        if s.write_all(b"ok\n").is_err() {
            return;
        }
        loop {
            let mut n = [0u8; 4];
            if r.read_exact(&mut n).is_err() {
                return;
            }
            st.touch();
            let n = u32::from_le_bytes(n);
            let is_turn = n & TURN_BIT != 0;
            let is_voice = n & VOICE_BIT != 0;
            let n = n & !(TURN_BIT | VOICE_BIT);
            if n > MAX_SAMPLES {
                return;
            }
            let mut raw = vec![0u8; n as usize * 4];
            if r.read_exact(&mut raw).is_err() {
                return;
            }
            let samples: Vec<f32> = raw.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
            drop(raw);
            let j = if is_voice {
                let mut g = st.spk.lock().unwrap_or_else(|e| e.into_inner());
                if g.is_none() {
                    *g = Some(load_speaker(&api, &st.dir));
                }
                match g.as_ref().and_then(|s| s.as_ref()).and_then(|s| s.embed(&samples)) {
                    Some(e) => json!({"emb": e}).to_string(),
                    None => "{}".into(),
                }
            } else if is_turn {
                // Lazy-loaded on first end-of-turn question (~20 MB saved when EOT is unused).
                let mut g = st.turn.lock().unwrap_or_else(|e| e.into_inner());
                if g.is_none() {
                    *g = Some(load_turn(&st.dir));
                }
                match g.as_ref().and_then(|t| t.as_ref()).map(|t| t.predict(&samples)) {
                    Some(Ok(p)) => json!({"p": p}).to_string(),
                    Some(Err(e)) => {
                        log(&format!("end-of-turn model failed: {e}"));
                        "{}".into()
                    }
                    None => "{}".into(),
                }
            } else {
                rec.lock().unwrap_or_else(|e| e.into_inner()).decode_json(&samples).unwrap_or_else(|e| {
                    log(&format!("decode failed: {e}"));
                    "{}".to_string()
                })
            };
            st.touch();
            let mut out = (j.len() as u32).to_le_bytes().to_vec();
            out.extend_from_slice(j.as_bytes());
            if s.write_all(&out).is_err() {
                return;
            }
        }
    }

    /// `serve`: binds the socket at once (so an on-demand client can connect while
    /// the model loads), loads the model, says `loaded`, and answers on the socket
    /// until stdin ends or `--idle-secs` passes with no clients.
    pub fn serve(a: Args) -> ! {
        let dir = PathBuf::from(&a.local_dir);
        if let Some(why) = local::ready(&dir, &a.model) {
            fail(&why);
        }
        let _ = std::fs::remove_file(&a.socket);
        let l = UnixListener::bind(&a.socket).unwrap_or_else(|e| fail(&format!("cannot listen on {} ({e})", a.socket)));
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&a.socket, std::fs::Permissions::from_mode(0o600));
        }
        emit(json!({"event": "listening", "model": a.model}));
        let sock = a.socket.clone();
        std::thread::spawn(move || {
            let mut line = String::new();
            let mut i = std::io::stdin().lock();
            while i.read_line(&mut line).is_ok_and(|n| n > 0) && line.trim() != "stop" {
                line.clear();
            }
            let _ = std::fs::remove_file(&sock);
            crate::out::end()
        });
        let st: &'static Shared = Box::leak(Box::new(Shared {
            started: Instant::now(),
            load: (Mutex::new(LoadState::Loading), Condvar::new()),
            turn: Mutex::new(None),
            spk: Mutex::new(None),
            dir: dir.clone(),
            model: a.model.clone(),
            active: AtomicUsize::new(0),
            last_ms: AtomicU64::new(0),
        }));
        let sock_fail = a.socket.clone();
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let loaded = Api::load(&st.dir).and_then(|api| {
                let rec = Recognizer::create(&api, &st.dir, &st.model, THREADS)
                    .map_err(|e| format!("could not load the local model ({e})"))?;
                // the first decode pays for its buffers; a second of silence pays it now
                let _ = rec.decode_json(&vec![0.0; 16000]);
                trim();
                Ok((Arc::new(Mutex::new(rec)), api))
            });
            match loaded {
                Ok((rec, api)) => {
                    let quiet = rec.lock().map_or(0, |r| r.quiet);
                    let ms = t0.elapsed().as_millis() as u64;
                    let has_turn = local::turn_ok(&st.dir);
                    {
                        let mut g = st.load.0.lock().unwrap_or_else(|e| e.into_inner());
                        *g = LoadState::Ready(rec, api);
                        st.touch();
                        st.load.1.notify_all();
                    }
                    emit(json!({"event": "loaded", "ms": ms, "rss_kb": rss_kb(), "model": st.model, "turn": has_turn, "quiet": quiet}));
                }
                Err(e) => {
                    {
                        let mut g = st.load.0.lock().unwrap_or_else(|e| e.into_inner());
                        *g = LoadState::Failed(e.clone());
                        st.load.1.notify_all();
                    }
                    // Give waiting clients a moment to receive the error reply before exiting.
                    std::thread::sleep(Duration::from_millis(50));
                    let _ = std::fs::remove_file(&sock_fail);
                    fail(&e);
                }
            }
        });
        if a.idle_secs > 0 {
            let sock_idle = a.socket.clone();
            let idle_secs = a.idle_secs;
            let poll = Duration::from_secs(idle_secs / 2).clamp(Duration::from_millis(100), Duration::from_secs(5));
            std::thread::spawn(move || loop {
                std::thread::sleep(poll);
                let ready = matches!(&*st.load.0.lock().unwrap_or_else(|e| e.into_inner()), LoadState::Ready(..));
                if !ready || st.active.load(Ordering::SeqCst) > 0 {
                    continue;
                }
                let now = st.started.elapsed().as_millis() as u64;
                let last = st.last_ms.load(Ordering::SeqCst);
                if now.saturating_sub(last) >= idle_secs * 1000 {
                    let _ = std::fs::remove_file(&sock_idle);
                    emit(json!({"event": "idle_exit", "idle_secs": idle_secs, "rss_kb": rss_kb()}));
                    crate::out::end();
                }
            });
        }
        for s in l.incoming().flatten() {
            std::thread::spawn(move || {
                client(s, st);
                trim();
            });
        }
        fail("the socket closed")
    }
}

#[cfg(not(unix))]
pub fn serve(_: Args) -> ! {
    fail("serve is for Linux and macOS")
}
