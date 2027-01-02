use super::*;
use crate::{hub::Cfg, hub::Hub, presenter::Canned};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};

const ID: &str = "0b0e4c2a-1111-4222-8333-444455556666";
const SYM: &str = r#"(kicad_symbol_lib (version 20231120) (generator "x") (symbol "R" (property "Reference" "R" (at 0 0 0)) (symbol "R_1_1" (pin passive line (at 0 0 0) (length 1) (name "") (number "1")))))"#;
const MOD: &str = r#"(footprint "R_0402" (layer "F.Cu") (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu")))"#;

/// An Enterprise server with one released part. `code` is what it answers with (200: the part), `files` counts the files it gave.
struct Fake { url: String, code: Arc<AtomicU16>, files: Arc<AtomicUsize>, version: Arc<AtomicUsize>, model_code: Arc<AtomicU16> }
fn fake() -> Fake {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let f = Fake { url: format!("http://{}", l.local_addr().unwrap()), code: Arc::new(AtomicU16::new(200)), files: Default::default(), version: Arc::new(AtomicUsize::new(1)), model_code: Arc::new(AtomicU16::new(200)) };
    let (code, files, version, model_code) = (f.code.clone(), f.files.clone(), f.version.clone(), f.model_code.clone());
    std::thread::spawn(move || for c in l.incoming() {
        let Ok(mut c) = c else { return };
        let mut raw = vec![];
        let mut b = [0u8; 4096];
        while !raw.windows(4).any(|w| w == b"\r\n\r\n") { match c.read(&mut b) { Ok(n) if n > 0 => raw.extend_from_slice(&b[..n]), _ => break } }
        let text = String::from_utf8_lossy(&raw).to_string();
        let path = text.split(' ').nth(1).unwrap_or("").to_string();
        let now = code.load(Ordering::SeqCst);
        let mut answer = |status: u16, body: &str| { let _ = write!(c, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()); };
        if now != 200 { answer(now, "{}"); continue }
        let v = version.load(Ordering::SeqCst);
        if path == "/v1/librarian/parts?lifecycle=released" {
            answer(200, &json!([{"id": ID, "partNumber": "ACME-R-1", "mpn": "RC0402", "manufacturer": "Yageo", "category": "Resistors", "value": "10k", "packageName": "0402", "lifecycle": "released",
                "description": "Thick film", "datasheetUrl": "", "symbolRef": "", "footprintRef": "", "excludeFromBom": false, "excludeFromBoard": false, "attributes": {"Tolerance": "1%"},
                "updatedAt": format!("t{v}"), "version": v, "files": [{"kind": "model_3d", "name": "r 0402.step"}]}]).to_string());
            continue
        }
        let Some(kind) = path.strip_prefix(&format!("/v1/httplib/acme/artifacts/{ID}/")) else { answer(404, "{}"); continue };
        files.fetch_add(1, Ordering::SeqCst);
        match kind { "symbol_kicad" => answer(200, SYM), "footprint_kicad" => answer(200, MOD), "model_3d" => answer(model_code.load(Ordering::SeqCst), "ISO-10303-21;"), _ => answer(404, "{}") }
    });
    f
}

async fn hub(name: &str) -> (Arc<Enterprise>, crate::hub::TestHub) {
    let d = crate::plat::tmp::dir(&format!("ent-libs-{name}"));
    std::fs::write(d.join("events.jsonl"), "").unwrap();
    std::fs::write(d.join("token"), "tok").unwrap();
    let cfg = Cfg { home: d.to_path_buf(), version: "0.18.0".into(), commit: "c".into(), listen: "127.0.0.1:3799".into(), os: "linux".into(), arch: "x64".into() };
    let h = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    (Enterprise::new(&h), crate::hub::TestHub::new(h, d))
}
fn sign_in(ent: &Enterprise, url: &str) {
    super::super::write_secrets(&ent.hub.cfg.home, &Secrets { url: url.into(), token: "t".into(), org_slug: "acme".into(), org_name: "Acme".into(), ..Default::default() }).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_library_is_here_offline_and_goes_with_the_access() {
    let (ent, _d) = hub("life").await;
    assert_eq!(op(&ent, "get", &json!({})).await.state, State::SignedOut);
    let f = fake();
    sign_in(&ent, &f.url);
    let a = op(&ent, "get", &json!({})).await;
    assert_eq!((a.state, a.message.as_str()), (State::Ok, ""));
    let p = &a.data["parts"][0];
    assert_eq!((p["symbol"].as_str(), p["footprint"].as_str(), p["has_model"].as_bool()), (Some("acme-parts:ACME-R-1"), Some("acme-parts:R_0402"), Some(true)));
    assert_eq!((a.data["in_kicad"].as_str(), a.data["problems"].as_u64()), (Some("no_kicad"), Some(0)));
    let dir = dir_of(&ent.hub.cfg.home, &read_secrets(&ent.hub.cfg.home).unwrap());
    let sym = remote_libs::symbol_file(&dir, "acme-parts");
    assert!(std::fs::read_to_string(&sym).unwrap().contains("Yageo"));
    assert!(std::fs::read_to_string(remote_libs::footprint_dir(&dir, "acme-parts").join("R_0402.kicad_mod")).unwrap().contains("kicad-embed://r_0402.step"));

    // nothing changed: no file is asked for again; a new version: all three are
    assert_eq!(f.files.load(Ordering::SeqCst), 3);
    op(&ent, "sync", &json!({})).await;
    assert_eq!(f.files.load(Ordering::SeqCst), 3);
    f.version.store(2, Ordering::SeqCst);
    assert_eq!(op(&ent, "sync", &json!({})).await.data["parts"][0]["version"], 2);
    assert_eq!(f.files.load(Ordering::SeqCst), 6);

    // a file that does not arrive leaves the library as it was, and is asked for again
    f.version.store(3, Ordering::SeqCst);
    f.model_code.store(503, Ordering::SeqCst);
    let a = op(&ent, "sync", &json!({})).await;
    assert_eq!((a.state, a.data["parts"][0]["version"].as_u64()), (State::Offline, Some(2)));
    assert!(std::fs::read_to_string(remote_libs::footprint_dir(&dir, "acme-parts").join("R_0402.kicad_mod")).unwrap().contains("kicad-embed://"));
    f.model_code.store(200, Ordering::SeqCst);
    assert_eq!(op(&ent, "sync", &json!({})).await.data["parts"][0]["version"], 3);

    // offline, and a sign-in that ended: still here
    for (code, state) in [(503, State::Offline), (401, State::SignedOut)] {
        f.code.store(code, Ordering::SeqCst);
        let a = op(&ent, "sync", &json!({})).await;
        assert_eq!((a.state, a.data["total"].as_u64()), (state, Some(1)), "HTTP {code}");
        assert!(a.fetched_at > 0 && sym.is_file(), "HTTP {code}");
    }
    // a model goes into the project only while the policy can say it may
    f.code.store(200, Ordering::SeqCst);
    policy::set_revoked(&ent.hub.cfg.home, "ended".into());
    assert_eq!(op(&ent, "use_model", &json!({"id": ID, "thread": "t"})).await.state, State::NotAllowed);
    policy::clear(&ent.hub.cfg.home);
    // the organization says no: gone
    f.code.store(403, Ordering::SeqCst);
    let a = op(&ent, "sync", &json!({})).await;
    assert_eq!((a.state, a.data.is_null(), dir.exists()), (State::NotAllowed, true, false));
    // and it comes back with the access
    f.code.store(200, Ordering::SeqCst);
    assert!(op(&ent, "sync", &json!({})).await.is_ok());
    assert!(sym.is_file());
    // another account whose organization is not known yet sees none of it
    super::super::write_secrets(&ent.hub.cfg.home, &Secrets { url: f.url.clone(), token: "new".into(), ..Default::default() }).unwrap();
    let a = op(&ent, "sync", &json!({})).await;
    assert_eq!((a.state, a.data.is_null(), dir.exists()), (State::Error, true, false));
    sign_in(&ent, &f.url);
    assert!(op(&ent, "sync", &json!({})).await.is_ok() && sym.is_file());
    super::super::remove_secrets(&ent.hub.cfg.home).unwrap();
    tick(&ent).await;
    assert!(!dir.exists(), "signed out here");
}

#[test]
fn the_list_is_searched_and_narrowed_to_models() {
    let part = |n: &str, mpn: &str, m: &str| SavedPart { id: n.into(), part_number: n.into(), mpn: mpn.into(), model_file: m.into(), ..Default::default() };
    let l = Saved { parts: vec![part("A-1", "RP2350A", "a.step"), part("A-2", "RC0402", "")], ..Default::default() };
    let ids = |p: Value| data(&l, InKicad::Yes, &p)["parts"].as_array().unwrap().iter().map(|x| x["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(ids(json!({})), ["A-1", "A-2"]);
    assert_eq!(ids(json!({"q": "a- rp23"})), ["A-1"]);
    assert_eq!(ids(json!({"models": true})), ["A-1"]);
    assert_eq!(ids(json!({"limit": 1})), ["A-1"]);
    assert_eq!(data(&l, InKicad::Yes, &json!({"limit": 1}))["found"], 2);
}
