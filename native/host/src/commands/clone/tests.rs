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
    // a repository on this machine is known by its address, and only by the whole of it
    let (local, other) = (parse("file:///srv/git/kit.git").unwrap(), parse("file:///srv/other/kit.git").unwrap()); std::fs::create_dir_all(home.join("kit")).unwrap();
    git(&home.join("kit"), &["init", "-q"]); git(&home.join("kit"), &["remote", "add", "origin", &local.urls[0]]);
    assert_eq!(dest_state(&home.join("kit"), &local.origin, h), Dest::Same); assert!(matches!(dest_state(&home.join("kit"), &other.origin, h), Dest::Busy(_)));
    std::fs::create_dir_all(home.join("kit/docs")).unwrap(); std::fs::write(home.join("kit/docs/x"), "x").unwrap(); assert!(matches!(dest_state(&home.join("kit/docs"), &local.origin, h), Dest::Busy(_)));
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

// ---- submodules ----

type Asked = Arc<Mutex<Vec<String>>>;
/// Bare repositories in `dir` as `/o/<name>.git` over plain http, as files (git fetches from any web server). `/deny/` and `/o/priv...` answer 401, `/hang/` never answers, what is
/// not there 404. Every path asked for is kept.
async fn web(dir: &Path) -> (u16, Asked) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let port = l.local_addr().unwrap().port();
    let asked: Asked = Default::default(); let (a, d) = (asked.clone(), dir.to_path_buf());
    tokio::spawn(async move { loop { let Ok((mut s, _)) = l.accept().await else { return }; let (a, d) = (a.clone(), d.clone()); tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut q: Vec<u8> = vec![]; let mut b = [0u8; 4096];
        while !q.windows(4).any(|w| w == b"\r\n\r\n") { match s.read(&mut b).await { Ok(n) if n > 0 => q.extend_from_slice(&b[..n]), _ => return } }
        let q = String::from_utf8_lossy(&q).into_owned(); let p = q.split(' ').nth(1).unwrap_or("").split('?').next().unwrap_or("").trim_start_matches('/').to_string();
        a.lock().unwrap().push(p.clone());
        if p.starts_with("hang/") { tokio::time::sleep(std::time::Duration::from_secs(120)).await; return }
        let (code, body) = if p.starts_with("deny/") || p.starts_with("o/priv") { ("401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"", vec![]) } else { match std::fs::read(d.join(p.strip_prefix("o/").unwrap_or(&p))) { Ok(b) => ("200 OK", b), Err(_) => ("404 Not Found", vec![]) } };
        let _ = s.write_all(format!("HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).await; let _ = s.write_all(&body).await;
    }); } });
    (port, asked)
}
fn git(dir: &Path, args: &[&str]) -> String {
    let o = crate::proc::std_cmd(crate::proc::Kind::Local, "git").current_dir(dir).args(["-c", "user.name=t", "-c", "user.email=t@localhost", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr)); String::from_utf8_lossy(&o.stdout).trim().to_string()
}
const NO_COMMIT: &str = "1111111111111111111111111111111111111111";
/// A repository `name` in `dir`, served by `web` as `<name>.git`, with one file and `subs` (path, address, commit) as its submodules. Its commit.
fn repo(dir: &Path, name: &str, subs: &[(&str, String, String)]) -> String {
    let w = dir.join(name); std::fs::create_dir_all(&w).unwrap(); git(&w, &["init", "-q"]); std::fs::write(w.join("part.txt"), name).unwrap();
    let conf: String = subs.iter().map(|(p, u, _)| format!("[submodule \"{p}\"]\n\tpath = {p}\n\turl = {u}\n")).collect();
    if !conf.is_empty() { std::fs::write(w.join(".gitmodules"), conf).unwrap(); }
    git(&w, &["add", "-A"]);
    for (p, _, c) in subs { git(&w, &["update-index", "--add", "--cacheinfo", &format!("160000,{c},{p}")]); }
    git(&w, &["commit", "-q", "-m", "x"]); git(dir, &["clone", "-q", "--bare", name, &format!("{name}.git")]); git(&dir.join(format!("{name}.git")), &["update-server-info"]);
    git(&w, &["rev-parse", "HEAD"])
}
async fn clone_of(h: &Arc<Hub>, repo: String, dest: &Path) -> Value {
    let j = call(h, "clone.start", &json!({"repo": repo, "dest": dest.to_string_lossy(), "thread": false})).await.unwrap();
    until_over(j["id"].as_str().unwrap()).await
}
/// No folder of a clone's own is left beside `dest`.
fn no_stage(dest: &Path) -> bool { !std::fs::read_dir(dest.parent().unwrap()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(".bp-clone-")) }

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_clone_cut_short_left_goes_at_the_next_start_and_nothing_else() {
    let _turn = parent_turn(); let h = hub("stages").await; let fx = crate::plat::tmp::dir("clone-stages");
    let made = |n: &str| { let d = fx.join(n); std::fs::create_dir_all(d.join("sub")).unwrap(); std::fs::write(d.join("sub/f"), "x").unwrap(); d };
    let (left, other, mine, target) = (made(".bp-clone-c1-1"), made(".bp-clone-c9-9"), made("project"), made("target"));
    stage_set(&h, "c1-1", &left.to_string_lossy()).await; stage_set(&h, "c2-1", &mine.to_string_lossy()).await; stage_set(&h, "c3-1", &fx.join(".bp-clone-c3-1").to_string_lossy()).await;
    #[cfg(unix)] { std::os::unix::fs::symlink(&target, fx.join(".bp-clone-c4-1")).unwrap(); stage_set(&h, "c4-1", &fx.join(".bp-clone-c4-1").to_string_lossy()).await; }
    stages_left(&h).await;
    assert!(!left.exists(), "written down and left over"); assert!(other.join("sub/f").exists(), "not written down here"); assert!(mine.join("sub/f").exists(), "not a clone's own name"); assert!(target.join("sub/f").exists(), "behind a link");
    let open: Vec<String> = h.settings_with_prefix("clone.stage.").await.into_iter().filter(|(_, v)| !v.is_empty()).map(|(k, _)| k).collect();
    assert_eq!(open, if cfg!(unix) { vec!["clone.stage.c4-1".to_string()] } else { vec![] });
    // one that runs to its end is written down only for as long as it runs
    let (port, _) = web(&fx).await; repo(&fx, "plain", &[]); let j = clone_of(&h, format!("http://127.0.0.1:{port}/o/plain.git"), &fx.join("out")).await; assert_eq!(j["state"], "done", "{j}");
    let key = stage_key(j["id"].as_str().unwrap()); for _ in 0..100 { if h.setting(&key).await.unwrap_or_default().is_empty() { break } tokio::time::sleep(std::time::Duration::from_millis(20)).await; }
    assert_eq!(h.setting(&key).await.unwrap_or_default(), ""); assert!(fx.join("out/part.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_submodule_that_cannot_be_fetched_is_named_and_every_other_one_is_there() {
    let _turn = parent_turn(); let h = hub("subs").await; let fx = crate::plat::tmp::dir("clone-subs"); let (port, asked) = web(&fx).await;
    let at = |p: &str| format!("http://127.0.0.1:{port}/o/{p}.git");
    let good = repo(&fx, "good", &[]);
    let gone = |p: &'static str| (p, at("gone"), good.clone()); let ok = |p: &'static str| (p, at("good"), good.clone());
    // one inside another: the bad one in it does not take the good one after it along, nor the ones beside it
    let nest = repo(&fx, "nest", &[gone("in/a"), ok("in/b")]);
    // (addresses with a token and a password in them)
    let secret = |p: &'static str| (p, format!("http://tokenA:secretB@127.0.0.1:{port}/deny/x.git"), good.clone());
    let token = |p: &'static str| (p, format!("http://tokenC@127.0.0.1:{port}/deny/y.git"), good.clone());
    // Git config treats backslashes as escapes. A drive path needs a slash before the drive in a file URL.
    let local = fx.join("good.git").to_string_lossy().replace('\\', "/");
    let local_url = format!("file:///{}", local.trim_start_matches('/'));
    let cases: Vec<(&str, Vec<(&str, String, String)>, Vec<&str>)> = vec![
        ("none", vec![ok("a"), ok("libs/b"), ("n", at("good"), good.clone())], vec![]),
        ("first", vec![gone("a"), ok("b"), ok("c"), ok("d")], vec!["a"]),
        ("middle", vec![ok("a"), ok("b"), gone("c"), ok("d"), ok("e")], vec!["c"]),
        ("last", vec![ok("a"), ok("b"), ok("c"), gone("z")], vec!["z"]),
        ("two", vec![secret("a"), ok("b"), ok("c"), token("d"), ok("e")], vec!["a", "d"]),
        ("nested", vec![("a", at("nest"), nest.clone()), ok("b"), ("c", at("good"), NO_COMMIT.into()), ok("d")], vec!["c", "a/in/a"]),
        // (submodules may not come from a folder on this machine: git's own protection, kept)
        ("local", vec![("a", local_url.clone(), good.clone()), ok("b")], vec!["a"]),
    ];
    for (name, subs, bad) in cases {
        repo(&fx, name, &subs);
        if name == "local" { assert_eq!(git(&fx.join(name), &["config", "-f", ".gitmodules", "--get", "submodule.a.url"]), local_url); }
        asked.lock().unwrap().clear();
        let dest = fx.join(format!("out-{name}")); let j = clone_of(&h, at(name), &dest).await;
        assert_eq!((j["state"].as_str(), j["auth"].as_bool(), j["hold"].as_bool()), (Some("done"), Some(false), Some(!bad.is_empty())), "{name}: {j}");
        assert_eq!(std::fs::read_to_string(dest.join("part.txt")).unwrap(), name);
        let mut want: Vec<String> = subs.iter().map(|s| s.0.to_string()).collect(); if name == "nested" { want.extend(["a/in/a".to_string(), "a/in/b".to_string()]); }
        for p in want { assert_eq!(dest.join(&p).join("part.txt").is_file(), !bad.contains(&p.as_str()), "{name}: {p}: {j}"); }
        let notes = j["notes"].to_string();
        assert_eq!(notes.contains("didn't download"), !bad.is_empty(), "{name}: {notes}");
        for b in &bad { assert!(notes.contains(&format!("{b} (")), "{name}: {b} is named: {notes}"); }
        for s in ["tokenA", "secretB", "tokenC", "http://"] { assert!(!j.to_string().replace(&at(name), "").contains(s), "{name}: {s} is in {j}"); }
        assert_eq!(asked.lock().unwrap().iter().filter(|p| **p == format!("o/{name}.git/info/refs")).count(), 1, "{name}: the main repository is cloned once");
        assert!(git(&dest, &["status", "--porcelain"]).is_empty(), "{name}: the clone is clean"); assert!(no_stage(&dest));
        // the command in the note gets it once it is there
        if name == "first" { git(&fx, &["clone", "-q", "--bare", "good", "gone.git"]); git(&fx.join("gone.git"), &["update-server-info"]); git(&dest, &["submodule", "update", "--init", "--recursive"]); assert!(dest.join("a/part.txt").is_file()); std::fs::remove_dir_all(fx.join("gone.git")).unwrap(); }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_submodule_server_that_never_answers_ends_by_itself_and_cancel_there_leaves_nothing() {
    let _turn = parent_turn(); let h = hub("subs-hang").await; let fx = crate::plat::tmp::dir("clone-subs-hang"); let (port, asked) = web(&fx).await;
    let good = repo(&fx, "good", &[]); let hang = |p: &'static str| (p, format!("http://127.0.0.1:{port}/hang/{p}.git"), good.clone());
    repo(&fx, "main", &[hang("a"), ("b", format!("http://127.0.0.1:{port}/good.git"), good.clone()), hang("c")]);
    let main = format!("http://127.0.0.1:{port}/o/main.git"); let dest = fx.join("cancelled");
    let j = call(&h, "clone.start", &json!({"repo": main, "dest": dest.to_string_lossy(), "thread": false})).await.unwrap(); let id = j["id"].as_str().unwrap().to_string();
    for _ in 0..1000 { if asked.lock().unwrap().iter().any(|p| p.starts_with("hang/")) { break } tokio::time::sleep(std::time::Duration::from_millis(10)).await }
    assert_eq!(call(&h, "clone.cancel", &json!({"id": id})).await.unwrap()["cancelAccepted"], true);
    let j = until_over(&id).await; assert_eq!(j["state"], "cancelled", "{j}"); assert!(!dest.exists() && no_stage(&dest), "nothing is left");
    let dest = fx.join("waited"); let j = clone_of(&h, main, &dest).await;
    assert_eq!(j["state"], "done", "{j}"); assert!(dest.join("b/part.txt").is_file());
    assert!(j["notes"].to_string().contains("a (no connection to 127.0.0.1); c (no connection to 127.0.0.1)"), "{j}");
}

#[tokio::test]
async fn test_clones_reset_inherited_credential_helpers() {
    let d = crate::plat::tmp::dir("clone-helper");
    let config = d.join("global");
    std::fs::write(&config, "[credential]\n\thelper = inherited\n").unwrap();
    let out = git_cmd("http://127.0.0.1/example.git").current_dir(&d)
        .env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", config)
        .args(["config", "-z", "--get-all", "credential.helper"]).output().await.unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"inherited\0\0", "the empty last entry resets the helper list");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_main_repository_that_is_refused_fails_as_before() {
    let _turn = parent_turn(); let h = hub("subs-main").await; let fx = crate::plat::tmp::dir("clone-subs-main"); let (port, _) = web(&fx).await;
    let dest = fx.join("x"); let j = clone_of(&h, format!("http://127.0.0.1:{port}/deny/x.git"), &dest).await;
    assert_eq!((j["state"].as_str(), j["auth"].as_bool()), (Some("failed"), Some(true)), "{j}"); assert!(!dest.exists() && no_stage(&dest));
}

/// A clone of a repository with more than one address, as `owner/repo` has.
#[cfg(unix)]
fn clone_from(h: &Arc<Hub>, urls: [String; 2], dest: &Path) -> String {
    let id = new_id(); let r = Repo { urls: urls.to_vec(), origin: "127.0.0.1/o/main".into(), name: "main".into(), github: String::new() };
    push(&mut JOBS.lock().unwrap(), Job { id: id.clone(), repo: shown(&r), origin: r.origin.clone(), dest: dest.to_string_lossy().into_owned(), dest_key: String::new(), name: "main".into(), state: State::Running, phase: String::new(), pct: None,
        detail: String::new(), error: String::new(), auth: false, github: false, hold: false, notes: vec![], project: String::new(), thread: String::new(), started: 0, ended: 0, spec: json!({}), cancel: Default::default(), cancelled: Default::default() });
    let (h, i, d) = (h.clone(), id.clone(), dest.to_path_buf()); tokio::spawn(async move { run(h, i, r, d, false, Start::default()).await }); id
}
/// `owner/repo` is tried over https, then ssh. A private submodule beside a public main repository (`../priv.git`) used to come that way, by a second
/// clone of everything: it still does, without one.
#[cfg(unix)] #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_private_submodule_beside_its_repository_comes_by_ssh_as_before() {
    struct Ssh; impl Drop for Ssh { fn drop(&mut self) { *TEST_SSH.lock().unwrap_or_else(|e| e.into_inner()) = None; } }
    let _turn = parent_turn(); let h = hub("subs-ssh").await; let fx = crate::plat::tmp::dir("clone-subs-ssh"); let (port, asked) = web(&fx).await;
    // the stand-in runs git's server in the folder of the repositories; it refuses, or never answers, what a file names
    let ssh = fx.join("ssh"); let d = fx.display();
    crate::plat::tmp::exe(&ssh, format!("#!/bin/sh\nfor c; do :; done; echo \"$c\" >> '{d}/log'\ncase \"$c\" in *\"$(cat '{d}/refuse')\"*) echo 'git@x: Permission denied (publickey).' >&2; exit 255;; esac\ncase \"$c\" in *\"$(cat '{d}/hang')\"*) exec sleep 60;; esac\ncd '{d}' && eval \"$(echo \"$c\" | sed \"s,'o/,',\")\"\n"));
    let _off = Ssh; *TEST_SSH.lock().unwrap() = Some(format!("'{}'", ssh.display()));
    let (https, by_ssh) = (format!("http://127.0.0.1:{port}/o/"), "git@127.0.0.1:o/".to_string());
    let (open, private) = (repo(&fx, "open", &[]), repo(&fx, "priv", &[]));
    let rel = |p: &'static str, n: &str, c: &str| (p, format!("../{n}.git"), c.to_string());
    let nest = repo(&fx, "nest", &[rel("in", "priv", &private)]);
    repo(&fx, "main", &[rel("a", "priv", &private), rel("b", "open", &open), rel("n", "nest", &nest)]);
    repo(&fx, "abs", &[("a", format!("{https}priv.git"), private.clone()), rel("b", "open", &open)]);
    let set = |refuse: &str, hang: &str| { std::fs::write(fx.join("refuse"), refuse).unwrap(); std::fs::write(fx.join("hang"), hang).unwrap(); std::fs::write(fx.join("log"), "").unwrap(); asked.lock().unwrap().clear(); };
    let log = || std::fs::read_to_string(fx.join("log")).unwrap(); let from = |n: &str| [format!("{https}{n}.git"), format!("{by_ssh}{n}.git")];
    let there = |d: &Path| ["a", "b", "n/in"].map(|p| d.join(p).join("part.txt").is_file());
    let urls = |d: &Path, a: &str| { assert_eq!(git(d, &["config", "remote.origin.url"]), format!("{a}main.git")); assert_eq!(git(d, &["config", "submodule.b.url"]), format!("{a}open.git")); assert_eq!(git(&d.join("b"), &["config", "remote.origin.url"]), format!("{a}open.git")); };
    let once = || assert_eq!(asked.lock().unwrap().iter().filter(|p| p.ends_with("main.git/info/refs")).count(), 1, "the main repository is cloned once");

    set("nothing", "nothing"); let dest = fx.join("came"); let j = until_over(&clone_from(&h, from("main"), &dest)).await;
    assert_eq!((j["state"].as_str(), j["notes"].to_string().contains("submodule")), (Some("done"), false), "{j}"); assert_eq!(there(&dest), [true; 3]);
    urls(&dest, &by_ssh); assert_eq!(git(&dest.join("a"), &["config", "remote.origin.url"]), format!("{by_ssh}priv.git")); assert_eq!(git(&dest.join("n/in"), &["config", "remote.origin.url"]), format!("{by_ssh}priv.git"));
    once(); assert!(!log().contains("open"), "what is there is not fetched again: {}", log()); assert!(git(&dest, &["status", "--porcelain"]).is_empty());

    // ssh lets this machine in nowhere: asked once. It lets it into the main repository only: asked, and everything is as it was
    for (refuse, asks) in [("o/", 1), ("priv", 5)] {
        set(refuse, "nothing"); let dest = fx.join(format!("no-{asks}")); let j = until_over(&clone_from(&h, from("main"), &dest)).await; let n = j["notes"].to_string();
        assert_eq!(j["state"], "done", "{j}"); assert_eq!(there(&dest), [false, true, false]); assert!(n.contains("a (127.0.0.1 needs you to sign in") && n.contains("n/in (127.0.0.1 needs you to sign in"), "{n}");
        urls(&dest, &https); once(); assert_eq!(log().lines().count(), asks, "{}", log()); assert!(git(&dest, &["status", "--porcelain"]).is_empty());
    }
    // an address of its own is never changed into another
    set("nothing", "nothing"); let dest = fx.join("abs-out"); let j = until_over(&clone_from(&h, from("abs"), &dest)).await;
    assert_eq!(j["state"], "done"); assert!(j["notes"].to_string().contains("a (127.0.0.1 needs"), "{j}"); assert!(log().is_empty(), "{}", log()); assert_eq!(git(&dest, &["config", "remote.origin.url"]), format!("{https}abs.git"));
    // Cancel while ssh is asked
    set("nothing", "priv"); let dest = fx.join("stopped"); let id = clone_from(&h, from("main"), &dest);
    for _ in 0..1500 { if log().contains("priv") { break } tokio::time::sleep(std::time::Duration::from_millis(10)).await }
    assert!(cancel(&id)); let j = until_over(&id).await; assert_eq!(j["state"], "cancelled", "{j}"); assert!(!dest.exists() && no_stage(&dest));
}

#[test] fn a_submodules_failure_is_said_without_its_address() {
    use subs::{note, why, Why};
    for (t, w) in [("fatal: could not read Username for 'https://github.com': terminal prompts disabled", Why::SignIn), ("git@github.com: Permission denied (publickey).", Why::Key),
        ("fatal: unable to access 'http://x/': Could not resolve host: x", Why::Offline), ("ssh: connect to host x port 22: Connection timed out", Why::Offline), ("fatal: repository 'https://x/y' not found", Why::Missing),
        ("fatal: transport 'file' not allowed", Why::Kind), ("fatal: Fetched in submodule path 'c', but it did not contain 11", Why::Commit), ("fatal: write error: No space left on device", Why::DiskFull),
        ("error: unable to create file a: Filename too long", Why::LongName), ("fatal: something new", Why::Other)] { assert_eq!(why(t), w, "{t}"); }
    let n = note(&(0..23).map(|i| (format!("l{i}\u{7}"), "not found, or private".to_string())).collect::<Vec<_>>());
    assert!(n.starts_with("23 submodules didn't download: l0 (not found, or private); l1 (") && n.contains("; and 3 more. ") && !n.contains('\u{7}'), "{n}");
}
