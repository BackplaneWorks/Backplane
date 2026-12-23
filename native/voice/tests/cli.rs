//! The helper as the hub runs it, against the mock API; never calls OpenAI.
//! Each `voice.test.ts` behaviour has its test here.

mod common;
use backplane_voice::util::which;
use base64::Engine as _;
use common::*;
use serde_json::json;
use std::io::Read;
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::time::Duration;

#[test]
fn live_from_stdin_session_appends_commit_after_quiet_deltas_and_done() {
    let m = Mock::start();
    let t = tempfile::tempdir().unwrap();
    let kw = write_file(t.path(), "dictionary.txt", b"  AC-42 \n\npremium plan\n");
    let mut r = Run::new(&["live", "--source", "stdin", "--keywords-file", &kw, "--delay", "medium", "--language", "en", "--prompt", "KiCad talk"], &m.base, &[]);
    let pcm = [quiet(500), tone(1500, 8000.0), quiet(1000), tone(1000, 8000.0)].concat();
    r.write(&pcm);
    r.close_stdin();
    assert_eq!(r.done(), 0);

    let ws = m.ws();
    let s = &ws[0];
    assert_eq!(s["type"], "session.update");
    assert_eq!(s["session"]["type"], "transcription");
    assert_eq!(s["session"]["audio"]["input"]["format"], json!({"type": "audio/pcm", "rate": 24000}));
    assert!(s["session"]["audio"]["input"]["turn_detection"].is_null());
    assert!(s["session"]["audio"]["input"].as_object().unwrap().contains_key("turn_detection"));
    assert_eq!(
        s["session"]["audio"]["input"]["transcription"],
        json!({"model": "gpt-live-transcribe", "prompt": "KiCad talk", "keywords": ["AC-42", "premium plan"], "languages": ["en"], "delay": "medium"})
    );

    let appends = m.of_type("input_audio_buffer.append");
    assert!(!appends.is_empty());
    let mut sent = 0;
    for a in &appends {
        let b = base64::engine::general_purpose::STANDARD.decode(a["audio"].as_str().unwrap()).unwrap();
        assert_eq!(b.len() % 2, 0);
        sent += b.len();
    }
    assert!(sent < pcm.len()); // leading silence beyond the pre-roll is not sent
    assert_eq!(m.of_type("input_audio_buffer.commit").len(), 2);

    let ev = r.names();
    assert_eq!(ev[0], "ready");
    assert_eq!(r.events()[0], json!({"event": "ready", "recorder": "stdin", "device": "", "label": ""}));
    assert_eq!(ev.last().unwrap(), "end");
    assert!(ev.contains(&"stopping".to_string()));
    assert!(!ev.contains(&"error".to_string()));
    let dones = r.all("done");
    assert_eq!(dones.iter().map(|d| d["item"].as_str().unwrap()).collect::<Vec<_>>(), vec!["item_1", "item_2"]);
    let text = dones[0]["text"].as_str().unwrap();
    assert!(text.starts_with("seg1 ") && text.ends_with("ms"), "{text}");
    let deltas: String = r.all("delta").iter().filter(|e| e["item"] == "item_1").map(|e| e["text"].as_str().unwrap().to_string()).collect();
    assert_eq!(deltas, text);
}

fn stopped_how(sigterm: bool) {
    let m = Mock::start();
    let bin = fake_recorder("arecord", None);
    let mut r = Run::new(&["live"], &m.base, &[("PATH", Some(bin.path()))]);
    r.next("ready");
    // stop once the helper has heard the tone (a level above 0): by then it has more than the 0.1 s a commit needs, however slow the machine
    r.next_where("level", |e| e["v"].as_i64().unwrap_or(0) > 0);
    if sigterm {
        r.term();
    } else {
        r.write(b"stop\n");
    }
    assert_eq!(r.done(), 0);
    let ev = r.names();
    assert_eq!(ev[..2], ["ready", "stopping"]);
    assert_eq!(ev.last().unwrap(), "end");
    assert_eq!(m.of_type("input_audio_buffer.commit").len(), 1);
    assert!(r.all("done")[0]["text"].as_str().unwrap().starts_with("seg1"));
}

#[test]
fn live_from_a_recorder_stopped_by_sigterm_commits_and_ends_cleanly() {
    stopped_how(true);
}

#[test]
fn a_bad_key_is_a_401_error_event_recording_starts_before_the_session_opens() {
    let m = Mock::start();
    let mut r = Run::new(&["live", "--source", "stdin"], &m.base, &[("OPENAI_API_KEY", Some("bad"))]);
    r.close_stdin();
    assert_eq!(r.done(), 1);
    let ev = r.names();
    assert_eq!(ev.iter().filter(|e| *e == "error").count(), 1);
    assert_eq!(ev.last().unwrap(), "end");
    assert_eq!(r.next("error")["error"], "OpenAI rejected the API key (401)");
}

#[test]
fn audio_waits_for_the_session_and_goes_when_it_opens() {
    // a listener that answers only after a while: everything sent before is kept
    let m = Mock::start();
    let front = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = front.local_addr().unwrap();
    let back = m.base.trim_start_matches("http://").trim_end_matches("/v1").to_string();
    std::thread::spawn(move || {
        if let Ok((mut c, _)) = front.accept() {
            std::thread::sleep(Duration::from_millis(700));
            let mut b = std::net::TcpStream::connect(back).unwrap();
            let (mut c2, mut b2) = (c.try_clone().unwrap(), b.try_clone().unwrap());
            std::thread::spawn(move || std::io::copy(&mut c2, &mut b2));
            let _ = std::io::copy(&mut b, &mut c);
        }
    });
    let mut r = Run::new(&["live", "--source", "stdin"], &format!("http://{addr}/v1"), &[]);
    r.next("ready");
    r.write(&[quiet(300), tone(1000, 8000.0), quiet(900)].concat());
    r.close_stdin();
    assert_eq!(r.done(), 0);
    assert_eq!(m.of_type("input_audio_buffer.commit").len(), 1);
    assert_eq!(r.all("done").len(), 1);
}

#[test]
fn file_a_long_recording_goes_in_pieces_of_at_most_15_s_joined_with_a_space() {
    if which("ffmpeg").is_none() {
        eprintln!("ffmpeg not found: skipped");
        return;
    }
    let m = Mock::start();
    let t = tempfile::tempdir().unwrap();
    let p = write_file(t.path(), "long.wav", &wav(&tone(20000, 8000.0), RATE as u32));
    let mut r = Run::new(&["file", &p], &m.base, &[]);
    assert_eq!(r.done(), 0);
    assert_eq!(m.of_type("input_audio_buffer.commit").len(), 2);
    let text = r.all("done")[0]["text"].as_str().unwrap().to_string();
    assert_eq!(text, "seg1 10000ms seg2 10000ms");
}

#[test]
fn file_realtime_refused_falls_back_to_rest_a_400_about_keywords_retries_without_them() {
    use std::sync::atomic::Ordering;
    if which("ffmpeg").is_none() {
        eprintln!("ffmpeg not found: skipped");
        return;
    }
    let m = Mock::start();
    m.s.refuse_ws.store(true, Ordering::SeqCst);
    m.s.reject_hints.store(true, Ordering::SeqCst);
    let t = tempfile::tempdir().unwrap();
    let p = write_file(t.path(), "raw.wav", &wav(&tone(1000, 8000.0), RATE as u32));
    let kw = write_file(t.path(), "kw2.txt", b"AC-42\n");
    let mut r = Run::new(&["file", &p, "--keywords-file", &kw], &m.base, &[]);
    assert_eq!(r.done(), 0);
    assert_eq!(r.names(), vec!["ready", "done", "end"]);
    let rest = m.rest();
    assert_eq!(rest.len(), 2);
    assert_eq!(fields(&rest[0], "keywords[]").len(), 1);
    assert!(fields(&rest[1], "keywords[]").is_empty());
}

// ---- the local engine, without the engine

#[cfg(target_os = "linux")]
#[test]
fn a_runtime_of_another_version_is_refused_with_a_plain_error() {
    use backplane_voice::local::{c_library, onnx_library, runtime_dir, vad_path};
    if which("cc").is_none() {
        eprintln!("no C compiler: skipped");
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let rt = runtime_dir(t.path());
    std::fs::create_dir_all(&rt).unwrap();
    // a stand-in library whose only function is the version; anything else called would fail to link
    let c = t.path().join("v.c");
    std::fs::write(&c, "const char *SherpaOnnxGetVersionStr() { return \"9.9.9\"; }\n").unwrap();
    for lib in [c_library(), onnx_library()] {
        let s = spawning(|| Command::new("cc").arg("-shared").arg("-fPIC").arg(&c).arg("-o").arg(rt.join(lib)).spawn()).unwrap().wait().unwrap();
        assert!(s.success());
    }
    std::fs::copy(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("vad/silero_vad.onnx"), vad_path(t.path())).unwrap();
    let m = t.path().join("sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8");
    std::fs::create_dir_all(&m).unwrap();
    // the pinned sizes, sparse
    for (f, n) in [("encoder.int8.onnx", 652282309), ("decoder.int8.onnx", 7257753), ("joiner.int8.onnx", 1739080), ("tokens.txt", 9384)] {
        std::fs::File::create(m.join(f)).unwrap().set_len(n).unwrap();
    }
    let dir = t.path().to_str().unwrap();
    let mut r = Run::new(&["live", "--engine", "local", "--local-dir", dir, "--source", "stdin"], "http://127.0.0.1:9/v1", &[]);
    let e = r.next("error");
    r.close_stdin();
    assert_eq!(r.done(), 1);
    let m = e["error"].as_str().unwrap();
    assert!(m.starts_with("could not load the local model (the speech runtime is version 9.9.9, this helper needs 2.0.1"), "{m}");
    assert_eq!(r.names().last().unwrap(), "end");
    assert!(!r.names().contains(&"loaded".to_string()));
}

// ---- record

struct Raw {
    child: std::process::Child,
}

impl Raw {
    fn new(args: &[&str], path: &str) -> Raw {
        let child = spawning(|| Command::new(EXE).args(args).env_clear().env("PATH", path).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()).unwrap();
        Raw { child }
    }

    fn term(&self) {
        #[cfg(unix)]
        unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
        #[cfg(not(unix))]
        let _ = self.child.id();
    }

    /// Reads N bytes of stdout.
    fn take(&mut self, n: usize) -> Vec<u8> {
        let mut b = vec![0u8; n];
        self.child.stdout.as_mut().unwrap().read_exact(&mut b).unwrap();
        b
    }

    /// The rest of stdout, stderr and the exit code. stdin stays open until
    /// the exit (its end would be a stop); drop it first to ask for one.
    fn finish(mut self) -> (Vec<u8>, String, i32) {
        let stdin = self.child.stdin.take();
        let o = self.child.wait_with_output().unwrap();
        drop(stdin);
        (o.stdout, String::from_utf8_lossy(&o.stderr).into_owned(), o.status.code().unwrap_or(-1))
    }
}

#[test]
fn record_writes_the_recorders_pcm_to_stdout_until_sigterm() {
    let bin = Bins::new(&[]);
    let audio = tone(500, 8000.0);
    let p = bin.pcm("a.pcm", &audio);
    bin.script("arecord", &recorder_body(&format!("/bin/cat '{}'", p.display())));
    let mut r = Raw::new(&["record", "--rate", "8000", "--device", "hw:1"], bin.path());
    assert_eq!(r.take(audio.len()), audio);
    r.term();
    let (rest, err, code) = r.finish();
    assert_eq!(code, 0);
    assert!(rest.is_empty(), "{} more bytes", rest.len());
    assert!(err.contains("recording from arecord at 8000 Hz"), "{err}");
    let args = bin.args();
    assert!(args.contains("-r 8000") && args.contains("-c 1") && args.trim().ends_with("-D hw:1"), "{args}");
}

