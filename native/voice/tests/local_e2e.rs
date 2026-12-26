//! The real engine on recorded speech. Needs a downloaded folder, so it runs
//! only when both are set; `cargo test --offline` alone skips it:
//!   BACKPLANE_VOICE_LOCAL_DIR  a folder `local-install` filled
//!   BACKPLANE_VOICE_WAVS       a folder of 16 kHz mono WAVs with speech (the
//!                              model tarball's test_wavs/)
//! Run with --nocapture to see the words and the timings.

mod common;
use backplane_voice::session::Decoder;
use backplane_voice::sherpa;
use common::*;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn rig() -> Option<(String, PathBuf)> {
    match (std::env::var("BACKPLANE_VOICE_LOCAL_DIR"), std::env::var("BACKPLANE_VOICE_WAVS")) {
        (Ok(d), Ok(w)) => Some((d, PathBuf::from(w))),
        _ => {
            eprintln!("BACKPLANE_VOICE_LOCAL_DIR and BACKPLANE_VOICE_WAVS are not set: skipped");
            None
        }
    }
}

fn wavs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "wav")).collect();
    v.sort();
    assert!(!v.is_empty(), "no WAVs in {}", dir.display());
    v
}

/// The samples of a canonical WAV (the data chunk, wherever it is).
fn pcm_of(p: &Path) -> Vec<u8> {
    let b = std::fs::read(p).unwrap();
    let mut at = 12;
    while at + 8 <= b.len() {
        let n = u32::from_le_bytes([b[at + 4], b[at + 5], b[at + 6], b[at + 7]]) as usize;
        if &b[at..at + 4] == b"data" {
            return b[at + 8..(at + 8 + n).min(b.len())].to_vec();
        }
        at += 8 + n + (n & 1);
    }
    panic!("no data chunk in {}", p.display());
}

fn floats(pcm: &[u8]) -> Vec<f32> {
    pcm.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect()
}

fn norm(s: &str) -> Vec<String> {
    s.to_lowercase().split_whitespace().map(|w| w.chars().filter(|c| c.is_alphanumeric() || *c == '\'').collect::<String>()).filter(|w| !w.is_empty()).collect()
}

/// How many of WANT's words are in GOT.
fn overlap(got: &str, want: &str) -> f64 {
    let (g, w) = (norm(got), norm(want));
    w.iter().filter(|x| g.contains(x)).count() as f64 / w.len().max(1) as f64
}

/// Decoding directly: the reference for what the session should get.
fn reference(dir: &str, wav: &Path) -> String {
    let api = sherpa::Api::load(Path::new(dir)).unwrap();
    let mut rec = sherpa::Recognizer::create(&api, Path::new(dir), "parakeet-v2", 4).unwrap();
    let words = rec.decode(&floats(&pcm_of(wav)));
    words.iter().map(|w| w.0.as_str()).collect::<Vec<_>>().join(" ")
}

const NONE: &str = "http://127.0.0.1:9/v1";

fn live_run(dir: &str, extra: &[&str], feed: impl FnOnce(&mut Run)) -> Run {
    let mut args = vec!["live", "--engine", "local", "--local-dir", dir, "--source", "stdin"];
    args.extend_from_slice(extra);
    let mut r = Run::new(&args, NONE, &[]);
    feed(&mut r);
    let code = r.done();
    assert_eq!(code, 0, "{:?}", r.names());
    r
}

fn report(tag: &str, r: &Run) -> String {
    let dones = r.all("done");
    let text = dones.iter().map(|d| d["text"].as_str().unwrap()).collect::<Vec<_>>().join(" ");
    let loaded = r.next("loaded")["ms"].as_i64().unwrap();
    let hyps = r.all("hyp").len();
    let decode: Vec<i64> = dones.iter().map(|d| d["decode_ms"].as_i64().unwrap()).collect();
    let fin: Vec<i64> = dones.iter().map(|d| d["final_ms"].as_i64().unwrap()).collect();
    eprintln!("{tag}: loaded {loaded} ms, {hyps} hyp, decode_ms {decode:?}, final_ms {fin:?}: {text:?}");
    text
}

#[test]
fn live_in_real_time_hyps_settle_into_a_done_with_real_words() {
    let Some((dir, w)) = rig() else { return };
    for wav in wavs(&w).iter().take(2) {
        let want = reference(&dir, wav);
        let pcm = pcm_of(wav);
        // real time, 100 ms at a time, then a second of silence
        let all = [pcm, vec![0u8; 32000]].concat();
        let r = live_run(&dir, &[], |r| {
            let t0 = Instant::now();
            for (i, c) in all.chunks(3200).enumerate() {
                r.write(c);
                let at = Duration::from_millis(100 * (i as u64 + 1));
                if let Some(d) = at.checked_sub(t0.elapsed()) {
                    std::thread::sleep(d);
                }
            }
            r.close_stdin();
        });
        let ev = r.names();
        assert_eq!(ev[0], "ready");
        assert_eq!(ev.last().unwrap(), "end");
        assert!(ev.contains(&"loaded".to_string()) && !ev.contains(&"error".to_string()));
        assert!(!r.all("hyp").is_empty());
        let hyp = &r.all("hyp")[0];
        assert!(hyp["item"].as_str().unwrap().starts_with('l') && hyp["end"].as_i64().unwrap() > 0);
        let word = &hyp["words"][0];
        assert!(word[0].is_string() && word[1].is_i64() && word[2].is_i64() && word[3].is_i64());
        let done = &r.all("done")[0];
        assert!(done["words"].as_array().unwrap().len() > 2);
        assert!(done["final_ms"].as_i64().unwrap() >= 0);
        let text = report(wav.file_name().unwrap().to_str().unwrap(), &r);
        assert!(overlap(&text, &want) >= 0.9, "{text:?} against {want:?}");
    }
}

#[test]
fn a_resident_server_decodes_for_live_and_file_and_a_session_without_it_loads_its_own() {
    let Some((dir, w)) = rig() else { return };
    let wav = &wavs(&w)[0];
    let want = reference(&dir, wav);
    let t = tempfile::tempdir().unwrap();
    let sock = t.path().join("engine.sock");
    let sock = sock.to_str().unwrap();
    let mut srv = Run::new(&["serve", "--local-dir", &dir, "--socket", sock], NONE, &[]);
    let l = srv.wait_for("loaded", Duration::from_secs(60)).expect("loaded");
    // the recognizer's three sessions soon sleep between pieces of work (src/spin.rs)
    assert_eq!(l["quiet"], 3, "{l}");
    eprintln!("serve: loaded in {} ms, {} MB resident", l["ms"], l["rss_kb"].as_u64().unwrap() / 1024);
    let all = [pcm_of(wav), vec![0u8; 32000]].concat();
    // a live session and a ring's file at once, both through the one recognizer
    let p = wav.to_str().unwrap();
    let mut f = Run::new(&["file", p, "--engine", "local", "--local-dir", &dir, "--server", sock], NONE, &[]);
    let r = live_run(&dir, &["--server", sock], |r| {
        r.write(&all);
        r.close_stdin();
    });
    let loaded = r.next("loaded");
    assert_eq!(loaded["resident"], true, "{loaded}");
    assert!(loaded["ms"].as_i64().unwrap() < 200, "{loaded}");
    let text = report("resident", &r);
    let before = text.clone();
    assert!(overlap(&text, &want) >= 0.9, "{text:?} against {want:?}");
    assert_eq!(f.done(), 0);
    let ft = f.events()[1]["text"].as_str().unwrap().to_string();
    assert!(overlap(&ft, &want) >= 0.9, "{ft:?} against {want:?}");
    // no server there: the session builds its own
    let r = live_run(&dir, &["--server", &format!("{sock}.none")], |r| {
        r.write(&all);
        r.close_stdin();
    });
    assert_eq!(r.next("loaded")["resident"], false);
    let text = report("no server", &r);
    assert!(overlap(&text, &want) >= 0.9, "{text:?} against {want:?}");
    // BACKPLANE_VOICE_SPIN=1: onnxruntime is left alone, and the words are the same
    let mut alone = Run::new(&["serve", "--local-dir", &dir, "--socket", &format!("{sock}.alone")], NONE, &[("BACKPLANE_VOICE_SPIN", Some("1"))]);
    assert_eq!(alone.wait_for("loaded", Duration::from_secs(60)).expect("loaded")["quiet"], 0);
    let r = live_run(&dir, &["--server", &format!("{sock}.alone")], |r| {
        r.write(&all);
        r.close_stdin();
    });
    assert_eq!(report("left alone", &r), before);
    alone.close_stdin();
    assert_eq!(alone.done(), 0);
    // its stdin's end is the server's
    srv.close_stdin();
    assert_eq!(srv.done(), 0);
    assert!(!Path::new(sock).exists(), "the socket is removed");
}

