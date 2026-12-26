//! Download, check and unpack, against a local file server: never the real
//! pins, which the gated end-to-end run exercises.

mod common;
use backplane_voice::local::{self, c_library, install, onnx_library, plat, runtime_dir, vad_path, Model, Pin, Pins};
use base64::Engine as _;
use common::Files;
use sha2::{Digest, Sha256, Sha512};
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::Ordering;

fn tar_of(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut b = tar::Builder::new(vec![]);
    for (path, data) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        b.append_data(&mut h, path, *data).unwrap();
    }
    b.into_inner().unwrap()
}

fn tgz(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
    e.write_all(&tar_of(files)).unwrap();
    e.finish().unwrap()
}

fn sha256(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

fn sha512(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(Sha512::digest(b))
}

const DIR: &str = "model-dir";
const MODEL_FILES: [(&str, &[u8]); 4] = [("encoder.int8.onnx", b"encoder"), ("decoder.int8.onnx", b"d"), ("joiner.int8.onnx", b"j"), ("tokens.txt", b"t")];

struct Rig {
    files: Files,
    pins: Pins,
}

/// A runtime, a model file by file (`/hf-bad/`: its last file is another one), a VAD; the model comes by a redirect
/// as Hugging Face's do.
fn rig() -> Rig {
    let (c, o) = (format!("package/{}", c_library()), format!("package/{}", onnx_library()));
    let rt = tgz(&[(c.as_str(), b"lib".as_slice()), (o.as_str(), b"onnx"), ("package/sherpa-onnx.node", b"addon")]);
    let vad = b"silero".to_vec();
    let mut files = HashMap::from([("/rt.tgz".to_string(), rt.clone()), ("/vad.onnx".to_string(), vad.clone())]);
    for (n, b) in MODEL_FILES { files.insert(format!("/hf/{n}"), b.to_vec()); files.insert(format!("/hf-bad/{n}"), if n == "tokens.txt" { b"T".to_vec() } else { b.to_vec() }); files.insert(format!("/hf-long/{n}"), if n == "tokens.txt" { b"tt".to_vec() } else { b.to_vec() }); }
    let f = Files::start(files);
    let pins = Pins {
        runtimes: vec![(plat(), Pin { url: format!("{}/rt.tgz", f.base), size: None, sha256: None, sha512: Some(sha512(&rt)) })],
        models: vec![Model {
            id: "m".into(),
            label: "The Model".into(),
            dir: DIR.into(),
            size: MODEL_FILES.iter().map(|f| f.1.len() as u64).sum(),
            from: format!("{}/redirect/hf/", f.base),
            files: MODEL_FILES.iter().map(|(n, b)| (n.to_string(), b.len() as u64, sha256(b))).collect(),
        }],
        vad: Pin { url: format!("{}/vad.onnx", f.base), size: Some(vad.len() as u64), sha256: Some(sha256(&vad)), sha512: None },
        vad_bundled: None,
    };
    Rig { files: f, pins }
}

fn run(dir: &Path, pins: &Pins) -> (Result<(), String>, Vec<(String, u64, u64, String)>) {
    let mut seen = vec![];
    let mut p = |what: &str, done: u64, total: u64, phase: &str| seen.push((what.to_string(), done, total, phase.to_string()));
    let r = install(dir, "m", pins, &mut p);
    (r, seen)
}

fn no_stage(dir: &Path) -> bool {
    !std::fs::read_dir(dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(".stage"))
}

#[test]
fn installs_every_piece_then_writes_ready() {
    let r = rig();
    let t = tempfile::tempdir().unwrap();
    let (ok, seen) = run(t.path(), &r.pins);
    ok.unwrap();
    assert!(runtime_dir(t.path()).join(c_library()).exists());
    assert!(runtime_dir(t.path()).join(onnx_library()).exists());
    assert_eq!(std::fs::read(vad_path(t.path())).unwrap(), b"silero");
    assert!(t.path().join(DIR).join("encoder.int8.onnx").exists());
    assert_eq!(std::fs::read_to_string(t.path().join("ready-m")).unwrap(), "ok");
    assert!(no_stage(t.path()));
    let whats: Vec<(&str, &str)> = seen.iter().map(|s| (s.0.as_str(), s.3.as_str())).collect();
    assert_eq!(whats[0], ("voice activity model", "download"));
    assert!(whats.contains(&("speech runtime", "download")));
    assert!(whats.contains(&("speech runtime", "unpack")));
    assert!(whats.contains(&("The Model", "download")));
    // the model's progress is one download of all its files
    let of: Vec<_> = seen.iter().filter(|s| s.0 == "The Model").collect();
    assert!(of.iter().all(|s| s.3 == "download" && s.2 == 10) && of.windows(2).all(|w| w[0].1 <= w[1].1) && of.last().unwrap().1 == 10, "{of:?}");
    // a download's last word is all of it
    let last = seen.iter().filter(|s| s.0 == "voice activity model").next_back().unwrap();
    assert_eq!((last.1, last.2), (6, 6));
}

fn nothing_is_left(dir: &Path) {
    assert!(!dir.join(DIR).exists());
    assert!(!dir.join("ready-m").exists());
    assert!(no_stage(dir));
}

#[test]
fn a_wrong_checksum_says_which_file_and_leaves_nothing_in_place() {
    // the last of the four is another file of the same size, then one of another size, then one that is not there
    for (from, last, why) in [("hf-bad", "tokens.txt", "The Model: checksum mismatch (tokens.txt)"), ("hf-long", "tokens.txt", "The Model: 2 bytes, expected 1 (tokens.txt)"), ("hf", "gone.txt", "The Model: HTTP 404 (gone.txt)")] {
        let mut r = rig();
        r.pins.models[0].from = format!("{}/redirect/{from}/", r.files.base);
        r.pins.models[0].files[3].0 = last.into();
        let t = tempfile::tempdir().unwrap();
        assert_eq!(run(t.path(), &r.pins).0.unwrap_err(), why);
        nothing_is_left(t.path());
    }
    let mut r = rig();
    r.pins.runtimes[0].1.sha512 = Some("AAAA".into());
    let t = tempfile::tempdir().unwrap();
    assert_eq!(run(t.path(), &r.pins).0.unwrap_err(), "speech runtime: checksum mismatch");
    assert!(!runtime_dir(t.path()).exists());
    nothing_is_left(t.path());
}

/// The connection drops halfway through the encoder, twice: it starts anew, and what is installed is whole. Dropped every time: an error, nothing in place.
#[test]
fn a_cut_download_starts_anew() {
    std::env::set_var("BACKPLANE_VOICE_RETRY_MS", "1");
    for (cuts, whole) in [(4, true), (99, false)] {
        let mut r = rig();
        // the VAD and the runtime are the first two asks
        r.pins.models[0].from = format!("{}/cut/{cuts}/hf/", r.files.base);
        let t = tempfile::tempdir().unwrap();
        let (ok, _) = run(t.path(), &r.pins);
        assert_eq!(ok.is_ok(), whole, "{ok:?}");
        if whole {
            all_hash_checked(t.path(), &r);
            assert_eq!(r.files.hits.load(Ordering::SeqCst), 2 + 2 + 4, "two cut, then each of the four once");
        } else {
            assert!(ok.unwrap_err().ends_with("(encoder.int8.onnx)"));
            assert_eq!(r.files.hits.load(Ordering::SeqCst), 2 + 4, "four tries, then no more");
            nothing_is_left(t.path());
        }
    }
}

/// Every file an install leaves is there, not empty, and the hash its pin or the runtime's manifest gives.
fn all_hash_checked(dir: &Path, r: &Rig) {
    let vad = std::fs::read(vad_path(dir)).unwrap();
    assert!(!vad.is_empty() && Some(sha256(&vad)) == r.pins.vad.sha256);
    for (n, size, sha) in &r.pins.models[0].files {
        let b = std::fs::read(dir.join(DIR).join(n)).unwrap();
        assert!(!b.is_empty() && b.len() as u64 == *size && sha256(&b) == *sha, "{n}");
    }
    let rt = runtime_dir(dir);
    let list = std::fs::read_to_string(rt.join(".files")).unwrap();
    let names: Vec<&str> = list.lines().map(|l| l.splitn(3, ' ').nth(2).unwrap()).collect();
    let mut want = vec![c_library(), onnx_library(), "sherpa-onnx.node"];
    want.sort();
    assert_eq!(names, want);
    for l in list.lines() {
        let mut it = l.splitn(3, ' ');
        let (size, sha, name) = (it.next().unwrap().parse::<u64>().unwrap(), it.next().unwrap(), it.next().unwrap());
        let b = std::fs::read(rt.join(name)).unwrap();
        assert!(size > 0 && b.len() as u64 == size && sha256(&b) == sha, "{name}");
    }
    assert_eq!(std::fs::read_to_string(dir.join("ready-m")).unwrap(), "ok");
}

/// What a crash in the middle of an install left on 2026-11-09: the names in place and no bytes (the renames reached the
/// disk, the data did not), a dead install's staging folder, and a later install's ready mark. The next install mends it.
#[test]
fn an_install_into_a_fresh_home_is_whole_and_one_a_crash_emptied_is_mended() {
    let r = rig();
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("voice/local");
    run(&dir, &r.pins).0.unwrap();
    all_hash_checked(&dir, &r);

    for f in std::fs::read_dir(runtime_dir(&dir)).unwrap().flatten() {
        std::fs::File::create(f.path()).unwrap();
    }
    std::fs::File::create(vad_path(&dir)).unwrap();
    let dead = dir.join(".stage-999999999");
    std::fs::create_dir_all(dead.join("rt")).unwrap();
    std::fs::File::create(dead.join("runtime.tgz")).unwrap();
    let s = local::status_with(&dir, &r.pins);
    assert_eq!((&s["runtime"], &s["vad"]), (&serde_json::json!(false), &serde_json::json!(false)));
    assert!(!dir.join("ready-m").exists(), "status drops a mark over broken files");

    let before = r.files.hits.load(Ordering::SeqCst);
    run(&dir, &r.pins).0.unwrap();
    assert_eq!(r.files.hits.load(Ordering::SeqCst), before + 2, "the runtime and the VAD again, not the model");
    all_hash_checked(&dir, &r);
    assert!(no_stage(&dir), "a dead install's staging folder goes");
}

