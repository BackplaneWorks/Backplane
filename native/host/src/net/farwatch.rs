//! "The design files there changed": how a design mirror on one of the owner's machines (remote KiCad, remote SolidCraft) learns that the
//! owner of the files has new ones, so it pulls and reloads its native editor. No picture crosses; only a few bytes saying "look again".
//!
//! Owning side: `design.watch {project, kind}` from a mirror registers `(link, project, kind)` for [`TTL`] (the mirror asks again while its
//! editor is open) and answers the folder's signature now. While any watch lives, one task looks at the watched folders each [`LOOK`]: a
//! signature is the names, sizes and modification times of the design files of that kind (no file is read), so whatever wrote them is seen:
//! an agent's `kicad_edit`, a `solidcraft_*` save, the person's own editor there, git. A signature that differs from the last one told goes to
//! the watcher over the persistent `/far/ws` as `{"k":"design","project","kind","sig"}`. `design.sig` answers the signature without
//! registering (a mirror whose link has no socket asks it each [`ASK`]).
//!
//! Mirror side: [`changed`] is the whole of it. It returns when the owner's signature is not the one the caller has: at once for a notice,
//! within [`ASK`] without a socket. A mirror's loop is `sig = changed(.., &sig).await?; pull; reload`.
use crate::hub::Hub;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::{broadcast, Notify};

/// How long a watch lives without being asked for again.
pub const TTL: Duration = Duration::from_secs(90);
/// How often the owner looks at a watched folder.
pub const LOOK: Duration = Duration::from_millis(700);
/// How often a mirror asks when no socket brings notices, and how often it renews its watch when one does (a third of [`TTL`]).
pub const ASK: Duration = Duration::from_secs(2);
const RENEW: Duration = Duration::from_secs(30);
const MAX_FILES: usize = 4096;

/// The kinds of design a mirror follows.
pub const KINDS: &[&str] = &["kicad", "solidcraft"];
const CAD_EXTS: &[&str] = &[".sc", ".solidcraft", ".step", ".stp", ".iges", ".igs", ".stl", ".3mf", ".obj", ".glb", ".fab.json"];

/// Whether `rel` (from the folder, `/`-separated) is one of the files a mirror of `kind` keeps.
pub fn follows(kind: &str, rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    match kind {
        "kicad" => crate::files::kicad::remote::is_syncable(rel),
        "solidcraft" => {
            if name == ".backplane.json" { return true }
            let l = name.to_ascii_lowercase();
            !l.starts_with('.') && !l.ends_with('~') && !l.ends_with(".tmp") && !l.ends_with(".bak") && CAD_EXTS.iter().any(|e| l.len() > e.len() && l.ends_with(e))
        }
        _ => false,
    }
}
fn skipped_dir(name: &str) -> bool { name.starts_with('.') || matches!(name, "target" | "node_modules" | "copies") || name.ends_with("-backups") }

/// The folder's signature for `kind`: its followed files' names, sizes and modification times, hashed. No file is opened.
pub fn signature(root: &Path, kind: &str) -> String {
    let mut rows: Vec<(String, u64, u128)> = vec![];
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            if rows.len() >= MAX_FILES { break }
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            let Ok(meta) = std::fs::symlink_metadata(e.path()) else { continue };
            if meta.file_type().is_symlink() { continue }
            if meta.is_dir() { if !skipped_dir(&name) && !crate::plat::tcc_protected_dir(&e.path()) { stack.push((e.path(), rel)); } }
            else if meta.is_file() && follows(kind, &rel) {
                let at = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
                rows.push((rel, meta.len(), at));
            }
        }
    }
    rows.sort();
    let mut h = Sha256::new();
    for (rel, len, at) in &rows { h.update(rel.as_bytes()); h.update([0]); h.update(len.to_be_bytes()); h.update(at.to_be_bytes()); }
    hex::encode(&h.finalize()[..12])
}

/// The folder a mirror of `kind` follows for a project here: KiCad's is the hardware checkout (`canonical::design_root`), a part's the project's.
async fn root_of(hub: &Arc<Hub>, project: &str, kind: &str) -> Option<PathBuf> {
    let root = { let m = hub.model().await; m.projects.get(project).filter(|p| !p.removed && !p.root.is_empty()).map(|p| p.root.clone()) }?;
    let p = PathBuf::from(if kind == "kicad" { crate::files::kicad::canonical::design_root(&root) } else { root });
    p.is_dir().then_some(p)
}
async fn sig_of(root: PathBuf, kind: String) -> String { tokio::task::spawn_blocking(move || signature(&root, &kind)).await.unwrap_or_default() }

// ----- owning side -----

type Key = (PathBuf, String, String, String); // home, link, project, kind
struct Watch { until: Instant, root: PathBuf, told: String }
fn watches() -> &'static Mutex<HashMap<Key, Watch>> { static W: OnceLock<Mutex<HashMap<Key, Watch>>> = OnceLock::new(); W.get_or_init(Default::default) }
fn looking() -> &'static Mutex<HashSet<PathBuf>> { static L: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new(); L.get_or_init(Default::default) }
fn wakers() -> &'static Mutex<HashMap<PathBuf, Arc<Notify>>> { static N: OnceLock<Mutex<HashMap<PathBuf, Arc<Notify>>>> = OnceLock::new(); N.get_or_init(Default::default) }

/// Wake the owning hub's folder-watch task immediately (e.g. after `kicad_edit` or `kicad.push` saves a design file)
/// so remote `/far/ws` mirrors receive the change notice without waiting for the [`LOOK`] poll interval.
pub fn notify_changed(home: &Path) {
    if let Some(n) = wakers().lock().unwrap().get(home).cloned() {
        n.notify_one();
    }
}

/// The links watching `project` here now (for a handler that wants to know whether anyone mirrors it).
pub fn watchers(home: &Path, project: &str) -> Vec<String> {
    let now = Instant::now();
    watches().lock().unwrap().iter().filter(|(k, w)| k.0 == home && k.2 == project && w.until > now).map(|(k, _)| k.1.clone()).collect()
}

/// The owning side of `design.watch` and `design.sig` (`rpc.rs`: only from one of the owner's own machines).
pub async fn serve(hub: &Arc<Hub>, link: &str, m: &str, p: &Value) -> Value {
    let err = |e: &str| json!({"t":"reply","ok":false,"error":e});
    let (project, kind) = (p["project"].as_str().unwrap_or(""), p["kind"].as_str().unwrap_or(""));
    if !KINDS.contains(&kind) { return err("kind is kicad or solidcraft") }
    let Some(root) = root_of(hub, project, kind).await else { return err("no such project here") };
    let sig = sig_of(root.clone(), kind.to_string()).await;
    if m == "design.watch" {
        let key = (hub.cfg.home.clone(), link.to_string(), project.to_string(), kind.to_string());
        watches().lock().unwrap().insert(key, Watch { until: Instant::now() + TTL, root, told: sig.clone() });
        if looking().lock().unwrap().insert(hub.cfg.home.clone()) { tokio::spawn(look(Arc::downgrade(hub), hub.cfg.home.clone())); }
    } else if m != "design.sig" { return err("unknown design method") }
    json!({"t":"reply","ok":true,"result":{"sig":sig}})
}

/// The one looking task of a hub: runs while it has a live watch.
async fn look(hub: std::sync::Weak<Hub>, home: PathBuf) {
    let wake = wakers().lock().unwrap().entry(home.clone()).or_insert_with(|| Arc::new(Notify::new())).clone();
    loop {
        tokio::select! {
            _ = tokio::time::sleep(LOOK) => {}
            _ = wake.notified() => {}
        }
        let now = Instant::now();
        let live: Vec<(Key, PathBuf, String)> = {
            let mut w = watches().lock().unwrap();
            w.retain(|k, v| k.0 != home || v.until > now);
            w.iter().filter(|(k, _)| k.0 == home).map(|(k, v)| (k.clone(), v.root.clone(), v.told.clone())).collect()
        };
        if live.is_empty() || hub.upgrade().is_none() {
            // (a watch registered between the look above and here starts a task of its own: `looking` is cleared under the watches' lock)
            let w = watches().lock().unwrap();
            if hub.upgrade().is_none() || !w.keys().any(|k| k.0 == home) {
                looking().lock().unwrap().remove(&home);
                wakers().lock().unwrap().remove(&home);
                return
            }
            continue;
        }
        let mut sigs: HashMap<(PathBuf, String), String> = HashMap::new(); // one look at a folder however many machines watch it
        for (key, root, told) in live {
            let k = (root.clone(), key.3.clone());
            let sig = match sigs.get(&k) { Some(s) => s.clone(), None => { let s = sig_of(root, key.3.clone()).await; sigs.insert(k, s.clone()); s } };
            if sig == told { continue }
            // told only once it went: a link with no socket now is told at the next look after it has one (or asks `design.sig` itself)
            if super::peerws::send_json(&home, &key.1, &json!({"k":"design","project":key.2,"kind":key.3,"sig":sig})) {
                if let Some(w) = watches().lock().unwrap().get_mut(&key) { w.told = sig; }
            }
        }
    }
}

// ----- mirror side -----

#[derive(Clone, Debug, PartialEq)]
pub struct Notice { pub home: PathBuf, pub link: String, pub project: String, pub kind: String, pub sig: String }
fn notices() -> &'static broadcast::Sender<Notice> { static N: OnceLock<broadcast::Sender<Notice>> = OnceLock::new(); N.get_or_init(|| broadcast::channel(256).0) }
/// Every notice any linked machine sends this process's hubs (filter by `home`, `link`, `project`, `kind`).
pub fn subscribe() -> broadcast::Receiver<Notice> { notices().subscribe() }
/// A `{"k":"design"}` message from `link` (`peerws.rs`, only from one of the owner's own machines).
pub fn notice(home: &Path, link: &str, v: &Value) {
    let g = |k: &str| v[k].as_str().unwrap_or("").to_string();
    if g("project").is_empty() || !KINDS.contains(&g("kind").as_str()) { return }
    let _ = notices().send(Notice { home: home.to_path_buf(), link: link.to_string(), project: g("project"), kind: g("kind"), sig: g("sig") });
}
/// Wake any `changed()` waiters for `(home, link)` immediately after `/far/ws` reconnects so they re-register `design.watch` and check for missed edits instead of waiting up to `RENEW` (30s).
pub fn on_peer_connected(home: &Path, link: &str) {
    let _ = notices().send(Notice { home: home.to_path_buf(), link: link.to_string(), project: String::new(), kind: String::new(), sig: String::new() });
}

/// Wait until the files of `project` on `link` are not as `have` says (a signature this gave before; "" answers the one now, at once).
/// Ok(the new signature): pull, reload, call again with it. Err: that machine cannot be asked now (wait a little and call again).
pub async fn changed(hub: &Arc<Hub>, link: &str, project: &str, kind: &str, have: &str) -> Result<String, String> {
    let mut rx = subscribe();
    let p = json!({"project": project, "kind": kind});
    let mut renewed: Option<Instant> = None;
    loop {
        let socket = super::peerws::connected(&hub.cfg.home, link);
        // with a socket the watch is renewed now and then and notices do the rest; without one every ask is a look
        if !socket || renewed.is_none_or(|t| t.elapsed() >= RENEW) {
            // (a link with no socket cannot be told: it asks the signature and leaves the owner's looker alone)
            let sig = super::farblob::ask(hub, link, if socket { "design.watch" } else { "design.sig" }, &p).await?["sig"].as_str().unwrap_or("").to_string();
            renewed = socket.then(Instant::now);
            if sig != have { return Ok(sig) }
        }
        let until = tokio::time::Instant::now() + if socket { RENEW } else { ASK };
        loop {
            match tokio::time::timeout_at(until, rx.recv()).await {
                Ok(Ok(n)) => {
                    if n.home == hub.cfg.home && n.link == link && n.kind.is_empty() {
                        renewed = None;
                        break;
                    }
                    if n.home == hub.cfg.home && n.link == link && n.project == project && n.kind == kind && n.sig != have {
                        return Ok(n.sig);
                    }
                }
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => { renewed = None; break } // notices were missed: ask
                Ok(Err(broadcast::error::RecvError::Closed)) => return Err("closed".into()),
                Err(_) => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signature_follows_only_the_design_files_of_its_kind() {
        let d = crate::plat::tmp::dir("farwatch-sig");
        std::fs::create_dir_all(d.join("mech")).unwrap();
        std::fs::create_dir_all(d.join(".git")).unwrap();
        std::fs::write(d.join("a.kicad_pcb"), b"(kicad_pcb)").unwrap();
        std::fs::write(d.join("mech/case.sc"), b"sc1").unwrap();
        let (k0, s0) = (signature(&d, "kicad"), signature(&d, "solidcraft"));
        assert_ne!(k0, s0);
        assert_eq!(k0, signature(&d, "kicad"), "nothing changed: the same");
        // files no mirror keeps change nothing
        std::fs::write(d.join("notes.txt"), b"x").unwrap();
        std::fs::write(d.join(".git/HEAD"), b"x").unwrap();
        std::fs::write(d.join("a.kicad_pcb.lck"), b"x").unwrap();
        std::fs::write(d.join("mech/case.sc.tmp"), b"x").unwrap();
        assert_eq!((signature(&d, "kicad"), signature(&d, "solidcraft")), (k0.clone(), s0.clone()));
        // a part changes the parts' signature (and the boards': a KiCad mirror keeps the project's models too); a board the boards' only
        std::fs::write(d.join("mech/case.sc"), b"sc22").unwrap();
        let s1 = signature(&d, "solidcraft"); assert_ne!(s1, s0);
        let k1 = signature(&d, "kicad"); assert_ne!(k1, k0);
        std::fs::write(d.join("a.kicad_pcb"), b"(kicad_pcb (x))").unwrap();
        assert_ne!(signature(&d, "kicad"), k1);
        assert_eq!(signature(&d, "solidcraft"), s1);
        // a new file and a removed one both show
        std::fs::write(d.join("mech/lid.step"), b"s").unwrap();
        let s2 = signature(&d, "solidcraft"); assert_ne!(s2, s1);
        std::fs::remove_file(d.join("mech/lid.step")).unwrap();
        assert_eq!(signature(&d, "solidcraft"), s1);
        assert!(follows("solidcraft", "mech/case.fab.json") && follows("solidcraft", ".backplane.json") && follows("solidcraft", "A.STEP"));
        assert!(!follows("solidcraft", "mech/.case.sc") && !follows("solidcraft", "a.kicad_pcb") && !follows("other", "a.sc") && !follows("solidcraft", ".sc"));
    }

    #[test]
    fn a_notice_reaches_subscribers_and_a_malformed_one_does_not() {
        let mut rx = subscribe();
        let home = PathBuf::from("/farwatch-notice-test");
        notice(&home, "l1", &json!({"k":"design","project":"p1","kind":"bogus","sig":"s"}));
        notice(&home, "l1", &json!({"k":"design","kind":"kicad","sig":"s"}));
        notice(&home, "l1", &json!({"k":"design","project":"p1","kind":"kicad","sig":"s9"}));
        let mut got = vec![];
        while let Ok(n) = rx.try_recv() { if n.home == home { got.push(n) } }
        assert_eq!(got, vec![Notice { home, link: "l1".into(), project: "p1".into(), kind: "kicad".into(), sig: "s9".into() }]);
    }

    /// Two hubs over a real `/far/ws`: B mirrors a project of A's. B stages a file larger than one request on A, learns A's signature, and is told
    /// (a notice, no asking) when a file there changes.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_mirror_stages_a_big_file_and_is_told_when_the_owners_files_change() {
        use crate::net::{farblob, farstore::FarStore, farsync::FarSync, peering::tests::{know, link_by_code, node_extra}, peerws, rpc::Router};
        let a = node_extra("farwatch-a", false, false, None).await;
        let b = node_extra("farwatch-b", false, false, None).await;
        know(&a, &b); know(&b, &a);
        let link = link_by_code(&a, &b).await; // b asked a: the link is the same id on both
        let proj = a.home.join("proj"); std::fs::create_dir_all(proj.join("mech")).unwrap();
        std::fs::write(proj.join("mech/case.sc"), b"v1").unwrap();
        a.hub.commit(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":proj.to_string_lossy(),"at":1})).await.unwrap();
        let sa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone());
        let sb = FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone());
        b.hub.set_far_router(Arc::new(Router::with_copy(sb.clone(), false)));
        peerws::start(&a.hub, sa.clone()); peerws::start(&b.hub, sb.clone());
        let la = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url_a = format!("http://127.0.0.1:{}", la.local_addr().unwrap().port());
        let ha = a.hub.clone();
        let srv = tokio::spawn(async move { loop { let Ok((s, _)) = la.accept().await else { break }; let h = ha.clone(); tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; }); } });
        let (hb, sb2, l2) = (b.hub.clone(), sb.clone(), link.clone());
        let conn = tokio::spawn(async move { let _ = peerws::connect_outbound(hb, sb2, l2, url_a).await; });
        for _ in 0..100 { if peerws::connected(&a.home, &link) && peerws::connected(&b.home, &link) { break } tokio::time::sleep(Duration::from_millis(40)).await; }
        assert!(peerws::connected(&a.home, &link) && peerws::connected(&b.home, &link), "the socket is open both ways");

        // a file of several requests' size is staged whole on A, and only as that link's
        let big: Vec<u8> = (0..farblob::PIECE * 4 + 99).map(|i| (i % 253) as u8).collect();
        let sha = farblob::upload(&b.hub, &link, &big).await.unwrap();
        assert_eq!(farblob::staged(&a.home, &link, &sha).as_deref(), Some(&big[..]));
        assert_eq!(farblob::upload(&b.hub, &link, &big).await.unwrap(), sha, "held there already");
        assert!(std::fs::read(proj.join("mech/case.sc")).unwrap() == b"v1", "staging touches no project file");

        // the signature now, at once; then nothing until a file there changes
        let s0 = changed(&b.hub, &link, "p1", "solidcraft", "").await.unwrap();
        assert_eq!(s0, signature(&proj, "solidcraft"));
        assert_eq!(watchers(&a.home, "p1"), vec![link.clone()]);
        let (hb, l3, s0c) = (b.hub.clone(), link.clone(), s0.clone());
        let wait = tokio::spawn(async move { changed(&hb, &l3, "p1", "solidcraft", &s0c).await });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!wait.is_finished(), "nothing changed: still waiting");
        std::fs::write(proj.join("notes.txt"), b"x").unwrap(); // not a design file: no notice
        std::fs::write(proj.join("mech/case.sc"), b"v2 by an agent there").unwrap();
        let s1 = tokio::time::timeout(Duration::from_secs(10), wait).await.expect("told in time").unwrap().unwrap();
        assert_ne!(s1, s0);
        assert_eq!(s1, signature(&proj, "solidcraft"));
        // an unknown project or kind is refused
        assert!(changed(&b.hub, &link, "nope", "kicad", "").await.is_err());
        assert!(changed(&b.hub, &link, "p1", "pixels", "").await.is_err());
        conn.abort(); srv.abort();
    }
    #[test] fn signature_skips_macos_tcc_protected_dirs() {
        let d = crate::plat::tmp::dir("fw-tcc");
        std::fs::create_dir_all(d.join("mech")).unwrap();
        std::fs::write(d.join("mech/case.sc"), b"v1").unwrap();
        let before = signature(&d, "solidcraft");
        std::fs::create_dir_all(d.join("Library/Application Support/AddressBook")).unwrap();
        std::fs::write(d.join("Library/Application Support/AddressBook/bad.sc"), b"x").unwrap();
        std::fs::create_dir_all(d.join("Pictures/Photos Library.photoslibrary")).unwrap();
        std::fs::write(d.join("Pictures/Photos Library.photoslibrary/bad.sc"), b"x").unwrap();
        assert_eq!(signature(&d, "solidcraft"), before, "TCC-protected dirs must not be descended into");
    }

    #[tokio::test]
    async fn notify_changed_wakes_look_before_poll_interval() {
        use super::super::{farstore::FarStore, farsync::FarSync, peering::tests::{know, link_by_code, node_extra}, peerws, rpc::Router};
        let (a, b) = (node_extra("fw-wake-a", false, false, None).await, node_extra("fw-wake-b", false, false, None).await);
        know(&a, &b); know(&b, &a);
        let link = link_by_code(&a, &b).await;
        let proj = a.home.join("proj");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(proj.join("board.kicad_pcb"), b"(kicad_pcb (v 1))").unwrap();
        a.hub.commit(&json!({"$":"ProjectCreated","id":"pw","title":"Wake","root":proj.to_string_lossy(),"at":1})).await.unwrap();
        let (sa, sb) = (FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone()), FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone()));
        b.hub.set_far_router(Arc::new(Router::with_copy(sb.clone(), false)));
        peerws::start(&a.hub, sa.clone()); peerws::start(&b.hub, sb.clone());
        let la = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url_a = format!("http://127.0.0.1:{}", la.local_addr().unwrap().port());
        let ha = a.hub.clone();
        let srv = tokio::spawn(async move { loop { let Ok((s, _)) = la.accept().await else { break }; let h = ha.clone(); tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; }); } });
        let (hb, sb2, l2) = (b.hub.clone(), sb.clone(), link.clone());
        let conn = tokio::spawn(async move { let _ = peerws::connect_outbound(hb, sb2, l2, url_a).await; });
        for _ in 0..80 { if peerws::connected(&a.home, &link) && peerws::connected(&b.home, &link) { break } tokio::time::sleep(Duration::from_millis(40)).await; }
        assert!(peerws::connected(&a.home, &link));

        let s0 = changed(&b.hub, &link, "pw", "kicad", "").await.unwrap();
        let (hb2, l3, s0c) = (b.hub.clone(), link.clone(), s0.clone());
        let wait = tokio::spawn(async move { changed(&hb2, &l3, "pw", "kicad", &s0c).await });
        tokio::time::sleep(Duration::from_millis(120)).await;
        let t0 = Instant::now();
        std::fs::write(proj.join("board.kicad_pcb"), b"(kicad_pcb (v 2 edited))").unwrap();
        notify_changed(&a.home);
        let s1 = tokio::time::timeout(Duration::from_secs(5), wait).await.expect("woke in time").unwrap().unwrap();
        let dt = t0.elapsed();
        assert_ne!(s1, s0);
        assert!(dt < Duration::from_millis(400), "notify_changed should beat LOOK=700ms (got {dt:?})");
        conn.abort(); srv.abort();
    }
}
