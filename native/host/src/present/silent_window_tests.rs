//! Windows on a project whose drive went: each page of it is drawn while the hub's state is read-locked, so nothing in there may wait for the folder.
use super::{offdisk, screen::Recent, NotPorted, Routed};
use crate::{files::reach, hub::{Cfg, Conn, Hub}, session::CONTROL_ID_FLOOR};
use serde_json::{json, Value};
use std::{sync::{atomic::{AtomicU64, Ordering::SeqCst}, Arc}, time::{Duration, Instant}};

/// Far under the time a silenced folder is given up after, and far over what a picture takes on a busy computer.
const SOON: Duration = Duration::from_secs(reach::tests::WAIT.as_secs() - 2);
/// A setting of nobody's that the state the windows are drawn from keeps (state/policy.rs `lean_keeps`; any other is only in the log).
const KEPT: &str = "mouse.test";

struct Window { hub: Arc<Hub>, c: Conn, thread: String, view: String, rev: u64 }
impl Window {
    fn new(hub: &Arc<Hub>, thread: &str) -> Window { Window { hub: hub.clone(), c: hub.connect(true).0, thread: thread.into(), view: String::new(), rev: 0 } }
    /// The viewer as this window has it after `action` ("" a picture alone), and how long the hub took.
    async fn ask(&mut self, action: &str, value: &str) -> (Value, Duration) {
        let (thread, took) = self.picture(action, value).await;
        (thread["viewer"].clone(), took)
    }
    async fn picture(&mut self, action: &str, value: &str) -> (Value, Duration) {
        static ID: AtomicU64 = AtomicU64::new(1);
        self.rev += 1;
        let mut p = json!({"version":1,"hub":"h","generation":self.c.gen,"epoch":self.hub.epoch,"requestRevision":self.rev,"viewId":self.view,"target":{"kind":"thread","id":self.thread},
            "nativeSidebar":1,"client":{"kind":"desktop"},"session":{"sel":self.thread,"drafts":{"@ob.closed":"1"},"open":{}}});
        if !action.is_empty() { p["action"] = json!(action); p["value"] = json!(value); }
        let t = Instant::now(); let hub = self.hub.clone();
        let out = hub.view_request(&mut self.c, json!(CONTROL_ID_FLOOR + ID.fetch_add(1, SeqCst)), if self.rev == 1 { "view.open" } else { "view.update" }, &json!({"p":p})).await;
        let took = t.elapsed(); let a = out.iter().find(|a| a["t"] == "reply").expect("an answer"); assert_eq!(a["ok"], true, "{action} {value}: {}", a["error"]);
        if let Some(v) = a["result"]["viewId"].as_str() { self.view = v.into(); }
        (a["result"]["shown"]["thread"].clone(), took)
    }
}
fn labels(v: &Value) -> Vec<&str> { v["files"]["rows"].as_array().into_iter().flatten().filter_map(|r| r["label"].as_str()).collect() }

/// A cold hub must be able to reopen an in-flight turn even if only its history contains sigils.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn running_thread_reopens_after_replay_with_unicode_mentions() {
    let home = crate::plat::tmp::canonical("mention-home");
    let project = crate::plat::tmp::canonical("mention-project");
    let prompt = "请检查 50% — “board” 🚀 %rocket";
    let log = crate::store::Store::open(&home.join("events.jsonl")).unwrap();
    for event in [
        json!({"$":"ProjectCreated","id":"p","title":"Rocket","root":project.to_string_lossy(),"at":1}),
        json!({"$":"ThreadCreated","id":"tx","project":"p","title":"Board","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
        json!({"$":"MessagePosted","thread":"tx","msg":"m1","role":"user","text":prompt,"at":3}),
        json!({"$":"TurnChanged","thread":"tx","state":"running","at":4}),
    ] { log.append(&event.to_string()).unwrap(); }
    drop(log);
    let screen = Recent::new();
    let cfg = Cfg { home: home.to_path_buf(), version: "1".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
    let hub = Hub::start(cfg, Arc::new(Routed::new(Arc::new(NotPorted), vec![Box::new(screen.clone())], &home, false))).await.unwrap();
    screen.bind(&hub);
    let pol = crate::statehost::start_unshared(hub.clone());
    tokio::time::timeout(Duration::from_secs(15), async {
        while !pol.booted() { tokio::time::sleep(Duration::from_millis(5)).await; }
    }).await.unwrap();

    let mut win = Window::new(&hub, "tx");
    let (opened, _) = win.picture("", "").await;
    let rows = opened["entries"].as_array().unwrap();
    assert!(rows.iter().any(|e| e["text"] == prompt && e["refs"][0]["word"] == "%rocket"));
    assert!(rows.iter().any(|e| e["id"] == "@working:tx"));
    let draft = "Привет, main почему не открывается? @ %rocket";
    let (updated, _) = win.picture("draft", draft).await;
    assert_eq!(updated["draft"], draft);
    assert_eq!(updated["draftRefs"][0]["word"], "%rocket");
    hub.commit(&json!({"$":"TurnChanged","thread":"tx","state":"completed","at":5})).await.unwrap();
    let (done, _) = win.picture("", "").await;
    let rows = done["entries"].as_array().unwrap();
    assert!(rows.iter().any(|e| e["text"] == prompt));
    assert!(!rows.iter().any(|e| e["id"] == "@working:tx"));
}

/// A new sheet still reaches the rail when every picture is a draft change.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn drafts_pick_up_a_new_sheet() {
    let home = crate::plat::tmp::canonical("draft-home");
    let project = crate::plat::tmp::canonical("draft-project");
    let root = project.to_string_lossy().into_owned();
    let screen = Recent::new();
    let cfg = Cfg { home: home.to_path_buf(), version: "1".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
    let hub = Hub::start(cfg, Arc::new(Routed::new(Arc::new(NotPorted), vec![Box::new(screen.clone())], &home, false))).await.unwrap();
    screen.bind(&hub);
    let pol = crate::statehost::start_unshared(hub.clone());
    let start = Instant::now();
    while !pol.booted() {
        assert!(start.elapsed() < Duration::from_secs(15));
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    hub.commit_many(&[
        json!({"$":"ProjectCreated","id":"p","title":"p","root":root,"at":1}),
        json!({"$":"ThreadCreated","id":"tx","project":"p","title":"t","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
    ]).await.unwrap();
    let mut win = Window::new(&hub, "tx");
    win.ask("", "").await;
    let (v, _) = win.ask("view", "").await;
    assert_eq!(v["has"]["schematic"], false);

    let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/files/fixtures/plot/ecc83-pp.kicad_sch");
    std::os::unix::fs::symlink(fixture, project.join("sheet.kicad_sch")).unwrap();
    let start = Instant::now();
    for i in 1.. {
        let (v, _) = win.ask("draft", &i.to_string()).await;
        if v["has"]["schematic"] == true { break }
        assert!(start.elapsed() < Duration::from_secs(15), "a new schematic never reached the rail");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Each page that shows the folder, open as its drive goes. The state can be written, the other project's window has its pictures and its new files, this one
/// is answered (a press too) and says what is wrong, and the listing is there again without a press once the folder answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_window_on_a_silent_folder_locks_nobody_out() {
    let (home, x, y) = (crate::plat::tmp::canonical("win-home"), crate::plat::tmp::canonical("win-away"), crate::plat::tmp::canonical("win-near"));
    let screen = Recent::new();
    let cfg = Cfg { home: home.to_path_buf(), version: "1".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
    let hub = Hub::start(cfg, Arc::new(Routed::new(Arc::new(NotPorted), vec![Box::new(screen.clone())], &home, false))).await.unwrap(); screen.bind(&hub);
    crate::files::watch_dir::start(hub.clone());
    let pol = crate::statehost::start_unshared(hub.clone()); for _ in 0..2000 { if pol.booted() { break } tokio::time::sleep(Duration::from_millis(5)).await } assert!(pol.booted());
    assert!(crate::state::fam::policy::lean_keeps(KEPT));
    let mut evs = vec![];
    for (p, d) in [("x", &x), ("y", &y)] {
        std::fs::create_dir_all(d.join("mech")).unwrap(); std::fs::create_dir_all(d.join("mfg")).unwrap();
        for (f, t) in [("a.txt", "a"), ("note.md", "# note"), ("b.kicad_pcb", "(kicad_pcb)"), ("b.kicad_pro", "{}"), ("b.kicad_sch", "(kicad_sch)"), ("sys.kicad_mbsch", r#"(kicad_mbsch (title "s") (module "c" (pcb "c.kicad_pcb")))"#), ("c.kicad_pcb", "(kicad_pcb)"), ("mech/p.stl", "solid p"), ("mfg/b-F_Cu.gtl", "G04 x*\nM02*\n")] { std::fs::write(d.join(f), t).unwrap() }
        evs.push(json!({"$":"ProjectCreated","id":p,"title":p,"root":d.to_string_lossy(),"at":1}));
        evs.push(json!({"$":"ThreadCreated","id":format!("t{p}"),"project":p,"title":p,"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}));
    }
    hub.commit_many(&evs).await.unwrap();
    let root = x.to_string_lossy().into_owned(); let words = offdisk::words(&root);
    let mut near = Window::new(&hub, "ty"); near.ask("", "").await; near.ask("view", "files").await; let mut n = 0;
    for (page, presses, open) in [("files", vec![("view", "files")], "files"), ("text", vec![("view", "files"), ("fm-open", "note.md")], "text"), ("picked", vec![("view", "files"), ("fm-open", "c.kicad_pcb")], "board"),
        ("gerbers", vec![("view", "gerbers")], "board"), ("mech", vec![("view", "mech")], "mech"), ("board", vec![("view", "board")], "board"), ("system", vec![("view", "system")], "system")] {
        let mut far = Window::new(&hub, "tx"); far.ask("", "").await;
        for (a, v) in &presses { far.ask(a, v).await; }
        let (v, _) = far.ask("", "").await; assert_eq!(v["open"], open, "{page}: {v}");
        if page == "files" { assert!(labels(&v).contains(&"a.txt"), "{v}") }
        let quiet = reach::tests::silence(&root); let t0 = Instant::now();
        // what is kept is old after LATE at most, and its look is late SAY later: the pages that say it, until then
        let worded = matches!(page, "files" | "text" | "mech" | "system"); while t0.elapsed() < if worded { offdisk::LATE * 2 + offdisk::SAY } else { offdisk::LATE * 2 } {
            let (_, took) = far.ask("", "").await; assert!(took < SOON, "{page}: a picture took {took:?}");
            n += 1; let v = format!("{n}"); let w = tokio::time::timeout(SOON, hub.commit(&json!({"$":"SettingSet","key":KEPT,"value":v,"at":3}))).await; assert!(matches!(w, Ok(Ok(_))), "{page}: a change of the state waits, or failed: {w:?}");
            let mut read = false; for _ in 0..250 { let (p, v) = (pol.clone(), v.clone()); if tokio::task::spawn_blocking(move || p.with_state(|st| st.settings.get(KEPT) == Some(&v))).await.unwrap() == Some(true) { read = true; break } tokio::time::sleep(Duration::from_millis(10)).await }
            assert!(read, "{page}: the state has not taken the change");
            let (o, took) = near.ask("", "").await; assert!(took < SOON && labels(&o).contains(&"a.txt"), "{page}: the other project's window, {took:?}");
        }
        let (v, _) = far.ask("", "").await; if page == "files" { assert_eq!((v["files"]["error"].as_str(), labels(&v).len()), (Some(words.as_str()), 0)) } if page == "text" { assert_eq!(v["file"]["error"], words.as_str(), "{v}") } if page == "mech" { assert!(v.to_string().contains("does not answer"), "{v}") }
        if page == "files" {
            // the other project's new file, by its watcher
            std::fs::write(y.join("new.txt"), "n").unwrap(); let t = Instant::now(); loop { if labels(&near.ask("", "").await.0).contains(&"new.txt") { break } assert!(t.elapsed() < Duration::from_secs(15), "a change in the other folder is not seen"); tokio::time::sleep(Duration::from_millis(100)).await }
        }
        if page == "system" {
            // Said when a look has hung for SAY. It begins LATE after the last one, or, when that one was slow (the rail asks on every page, so it
            // may have hung in the silence before), after as long as that one took, SAY at most: 2 * SAY in all, and what a busy computer adds.
            let mut v = v;
            while v["empty"].is_null() {
                assert!(t0.elapsed() < Duration::from_secs(15), "the page does not say that its folder is silent: {v}"); assert!(v["systems"].is_array(), "the list is gone before it is said: {v}");
                tokio::time::sleep(Duration::from_millis(50)).await; let took; (v, took) = far.ask("", "").await; assert!(took < SOON, "{page}: a picture took {took:?}");
            }
            eprintln!("{page}: said within {:?}", t0.elapsed());
            assert_eq!(v["empty"], words.as_str(), "{v}");
            let (v, took) = far.ask("draft", "still typing").await;
            assert!(took < SOON);
            assert_eq!(v["empty"], words.as_str(), "typing must not conceal a silent folder");
            // a board of it: not looked for, so not opened, and the page stays
            let full = x.join("c.kicad_pcb").to_string_lossy().replace('\\', "/"); let (v, took) = far.ask("system-board", &full).await;
            assert!(took < SOON && v["open"] == "system", "a press on a system's board looked at the folder, {took:?}: {}", v["open"]);
        }
        // a press in the silent folder: the first one waits for it, the next do not
        for (a, v) in presses.iter().chain(&[("view", "files"), ("view", "schematic")]) { let (_, took) = far.ask(a, v).await; assert!(took < SOON, "{page}: {a} {v} took {took:?}"); }
        let (_, took) = far.ask("view", "files").await; assert!(took < SOON, "{page}: {took:?}");
        // back: drawn without a press
        drop(quiet); let t = Instant::now();
        if page == "system" { // and its board opens again
            let full = x.join("c.kicad_pcb").to_string_lossy().replace('\\', "/"); far.ask("view", "system").await;
            loop { if far.ask("system-board", &full).await.0["open"] == "board" { break } assert!(t.elapsed() < Duration::from_secs(15), "its board does not open again"); tokio::time::sleep(Duration::from_millis(50)).await }
        }
        loop { let v = far.ask("", "").await.0; if v["open"] != "files" || (labels(&v).contains(&"a.txt") && v["files"]["error"] == "") { break } assert!(t.elapsed() < Duration::from_secs(15), "{page}: not back: {v}"); tokio::time::sleep(Duration::from_millis(50)).await }
    }
}

/// What a picture costs with this in it, printed: `BP_REACH_ROUNDS` pictures of a window with Files open, the folder on this computer's disk.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_picture_of_a_folder_that_answers() {
    let rounds: usize = std::env::var("BP_REACH_ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(20); let d = crate::plat::tmp::canonical("win-cost"); let root = d.to_string_lossy().into_owned();
    for i in 0..200 { std::fs::write(d.join(format!("f{i}.txt")), "x").unwrap() }
    let mut took: Vec<Vec<Duration>> = vec![vec![], vec![]];
    for _ in 0..rounds { for (i, mode) in [(0, offdisk::Mode::Draw), (1, offdisk::Mode::Press)] {
        let t = Instant::now(); if i == 1 { reach::ask_here(&root, offdisk::LATE).unwrap(); }
        let drawing = offdisk::Drawing::start(mode, Arc::new(|| {})); let r = root.clone();
        let _ = offdisk::kept("win-cost", &root, Duration::from_millis(250), move || crate::files::dir::list(std::path::Path::new(&r), "").unwrap_or_default()); let m = drawing.missed(); took[i].push(t.elapsed()); offdisk::read(m, Instant::now() + offdisk::LATE);
    } }
    for (v, what) in took.iter_mut().zip(["a drawing", "a press"]) { v.sort(); eprintln!("OFFDISK {what}: median {:?}, 95 % {:?}", v[v.len() / 2], v[(v.len() * 95 / 100).min(v.len() - 1)]); }
}

/// The first press of a thread's Delete says how many terminals are open in it: with another thread on show, and with none (Home). A thread without any, and a linked machine's, say nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn delete_asks_with_the_terminals_open_in_the_thread() {
    let home = crate::plat::tmp::canonical("del-home"); let screen = Recent::new();
    let cfg = Cfg { home: home.to_path_buf(), version: "1".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
    let hub = Hub::start(cfg, Arc::new(Routed::new(Arc::new(NotPorted), vec![Box::new(screen.clone())], &home, false))).await.unwrap(); screen.bind(&hub);
    let pol = crate::statehost::start_unshared(hub.clone()); for _ in 0..2000 { if pol.booted() { break } tokio::time::sleep(Duration::from_millis(5)).await } assert!(pol.booted());
    hub.commit_many(&["ta", "tb"].map(|t| json!({"$":"ThreadCreated","id":t,"project":"","title":t,"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}))).await.unwrap();
    assert!(hub.set_info("term.open", r#"{"ta":2}"#).await);
    for (shown, asked, want) in [("tb", "ta", json!(2)), ("", "ta", json!(2)), ("ta", "tb", Value::Null), ("tb", "m1~ta", Value::Null)] {
        let mut c = hub.connect(true).0; let target = if shown.is_empty() { json!({"kind":"recent","id":""}) } else { json!({"kind":"thread","id":shown}) };
        let p = json!({"version":1,"hub":"h","generation":c.gen,"epoch":hub.epoch,"requestRevision":1,"viewId":"","target":target,"nativeSidebar":1,"client":{"kind":"desktop"},"session":{"sel":shown,"drafts":{"@ob.closed":"1"},"open":{}},"action":"row-delete","value":asked});
        let out = hub.view_request(&mut c, json!(CONTROL_ID_FLOOR + 1), "view.open", &json!({"p":p})).await; let a = out.iter().find(|a| a["t"] == "reply").expect("an answer"); assert_eq!(a["ok"], true, "{shown}: {}", a["error"]);
        let d = &a["result"]["shown"]["deleting"]; assert!(d["id"].as_str().is_some_and(|i| i.ends_with(asked)), "{shown}: {d}"); assert_eq!(d["terms"], want, "{shown} asks {asked}: {d}");
    }
}
