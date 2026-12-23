//! Clone from git: the address forms, git's progress and failures in words, where a clone goes, the design found in it, gh's listings, and
//! whole clones of a local bare repository (the fixture) through `clone.start`: added as a project with its thread, a busy folder refused,
//! a hung server cancelled (its folder gone), a refusal for access said as one.
use super::*;
use crate::hub::{Cfg, Hub};
use serde_json::json;

/// The folder used last is one for the process (`LAST_PARENT`): the tests that read it or clone (which sets it) take turns, so a whole clone's
/// folder is never the "used last" of the test that expects none yet (it failed the land gate when they ran at once).
/// The lock is the module's own (`test_parent`), so tests elsewhere that read the default (commands/actions.rs) take the same turns.
fn parent_turn() -> std::sync::MutexGuard<'static, ()> { test_parent(false) }

#[test] fn every_address_form_people_paste_is_a_repository_and_a_folder_is_not() {
    let r = parse("o/Board").unwrap();
    assert_eq!((r.origin.as_str(), r.name.as_str(), r.github.as_str()), ("github.com/o/Board", "Board", "o/Board"));
    assert_eq!(r.urls, ["https://github.com/o/Board.git", "git@github.com:o/Board.git"], "owner/repo: https (gh's credentials), then ssh");
    for (t, origin, name) in [("https://github.com/o/Board.git", "github.com/o/Board", "Board"), ("https://github.com/o/Board/", "github.com/o/Board", "Board"),
        ("git@github.com:o/Board.git", "github.com/o/Board", "Board"), ("ssh://git@gitlab.example.com/g/sub/kit.git", "gitlab.example.com/g/sub/kit", "kit"),
        ("gitlab.com/g/kit", "gitlab.com/g/kit", "kit"), ("https://alex@github.com/o/r.git", "github.com/o/r", "r")] {
        let r = parse(t).unwrap_or_else(|| panic!("{t}"));
        assert_eq!((r.origin.as_str(), r.name.as_str()), (origin, name), "{t}");
    }
    assert_eq!(parse("https://github.com/o/Board.git").unwrap().urls, ["https://github.com/o/Board.git"], "a URL is cloned as typed");
    assert_eq!(parse("file:///srv/git/kit.git").unwrap().name, "kit");
    assert_eq!(parse("https://alex:ghp_secret@github.com/o/r.git"), None, "a password in the address is never taken");
    assert_eq!(redact("fatal: unable to access 'https://alex:ghp_x@github.com/o/r.git/': 403"), "fatal: unable to access 'https://alex@github.com/o/r.git/': 403");
    for t in ["", "~/projects/board", "/srv/x", "./a", "board", "a b/c", "o/r/x", "-o/r", "../r", "https://github.com", "o/..", "x.com/../etc/r", "file://rel/x"] { assert_eq!(parse(t), None, "{t:?}"); }
    assert!(parse_address("o/Board").is_none(), "/project o/Board is a folder");
    assert!(parse_address("https://github.com/o/Board").is_some() && parse_address("github.com/o/Board").is_some());
}

#[test] fn a_clone_goes_to_the_folder_used_last_and_never_into_one_that_holds_something() {
    let _turn = parent_turn(); LAST_PARENT.lock().unwrap().clear();
    let home = crate::plat::tmp::dir("clone-dest"); let h = home.to_str().unwrap();
    let r = parse("o/Board").unwrap();
    assert_eq!(default_parent(h), h, "no Documents: the home");
    std::fs::create_dir_all(home.join("Documents/Board/src")).unwrap();
    assert_eq!(PathBuf::from(default_parent(h)), home.join("Documents"));
    assert_eq!(default_dest(&format!("{h}/Documents"), &r, h), home.join("Documents/Board-2"), "a folder of that name holding something else: the next name");
    assert!(matches!(dest_state(&home.join("Documents/Board"), &r.origin, h), Dest::Busy(w) if w == "~/Documents/Board already exists and isn't empty. Pick another folder or name."));
    std::fs::create_dir_all(home.join("empty")).unwrap();
    assert_eq!(dest_state(&home.join("empty"), &r.origin, h), Dest::Empty);
    assert_eq!(dest_state(&home.join("none"), &r.origin, h), Dest::Free);
    std::fs::create_dir_all(home.join("same/.git")).unwrap(); std::fs::write(home.join("same/.git/config"), "[remote \"origin\"]\n\turl = git@github.com:o/Board.git\n").unwrap();
    assert_eq!(dest_state(&home.join("same"), &r.origin, h), Dest::Same);
    std::fs::create_dir_all(home.join("same/docs")).unwrap(); std::fs::write(home.join("same/docs/x.md"), "x").unwrap();
    assert!(matches!(dest_state(&home.join("same/docs"), &r.origin, h), Dest::Busy(_)), "a folder inside that clone is not the clone");
    assert_eq!(resolve("~/x", h).unwrap(), home.join("x")); assert!(resolve("rel/x", h).is_err() && resolve("/a/../b", h).is_err());
    let s = Start { repo: "o/Board".into(), parent: format!("{h}/empty"), name: "Mine".into(), ..Default::default() };
    assert_eq!(dest_of(&s, &r, h).unwrap(), home.join("empty/Mine"), "a folder name of the person's own");
    assert!(dest_of(&Start { name: "a/b".into(), ..s.clone() }, &r, h).is_err());
}

// ---- whole clones, of a bare repository on disk ----

async fn hub(tag: &str) -> crate::hub::TestHub {
    let dir = crate::plat::tmp::dir(&format!("clone-hub-{tag}"));
    std::fs::write(dir.join("events.jsonl"), "").unwrap(); std::fs::write(dir.join("token"), "tok").unwrap();
    let h = Hub::start(Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
    crate::commands::worktree::SUPPRESS.store(true, Relaxed);
    crate::commands::start(h.clone()); crate::hub::TestHub::new(h, dir)
}
async fn until_over(id: &str) -> Value {
    for _ in 0..3000 { let j = job_json(id).unwrap(); if j["state"] != "running" { return j } tokio::time::sleep(std::time::Duration::from_millis(10)).await }
    panic!("the clone never ended: {:?}", job_json(id))
}

/// A server that takes the connection and never answers (a clone that hangs), or answers every request with 401.
async fn server(answer: Option<&'static str>) -> u16 {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { loop { let Ok((mut s, _)) = l.accept().await else { return }; tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt}; let mut b = [0u8; 4096]; let _ = s.read(&mut b).await;
        match answer { Some(a) => { let _ = s.write_all(a.as_bytes()).await; } None => tokio::time::sleep(std::time::Duration::from_secs(120)).await }
    }); } });
    port
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hung_clone_is_cancelled_and_leaves_no_folder() {
    let _turn = parent_turn();
    let h = hub("cancel").await; let port = server(None).await;
    let fx = crate::plat::tmp::dir("clone-cancel"); let dest = fx.join("hung");
    let j = call(&h, "clone.start", &json!({"repo": format!("http://127.0.0.1:{port}/o/hung.git"), "dest": dest.to_string_lossy()})).await.unwrap();
    let id = j["id"].as_str().unwrap().to_string();
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    assert_eq!(job_json(&id).unwrap()["state"], "running");
    call(&h, "clone.cancel", &json!({"id": id})).await.unwrap();
    let j = until_over(&id).await; assert_eq!(j["state"], "cancelled", "{j}");
    assert!(!dest.exists(), "the folder it made is gone");
}

