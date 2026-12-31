//! Real programs on a real pty, and the actor against a real Hub on a temp home. No agents, no model.
use super::*;
use crate::{api::Caller, hub::{Cfg, Hub, Out}, presenter::Canned};
use std::time::{Duration, Instant};

fn dir(name: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("term-{name}")) }
async fn hub_in(name: &str) -> (Arc<Hub>, crate::plat::tmp::TempDir, crate::plat::tmp::TempDir) {
    let home = dir(&format!("{name}-home")); let work = dir(&format!("{name}-work"));
    std::fs::write(home.join("events.jsonl"), format!("{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"f\",\"root\":{},\"at\":1700000000}}\n{{\"$\":\"ThreadCreated\",\"id\":\"t1\",\"project\":\"p1\",\"title\":\"T\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000001}}\n", serde_json::to_string(&work.to_string_lossy()).unwrap())).unwrap();
    std::env::set_var("SHELL", "/bin/sh");
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    start(hub.clone()); (hub, home, work)
}
fn caller() -> Caller { Caller { gen: "1".into(), client: 1 } }
async fn rpc(hub: &Arc<Hub>, m: &str, p: Value) -> Value { let h = hub.rpc_for(m).expect("handler"); h.call(hub, &caller(), &json!(7), m, &p).await.remove(0) }
async fn wait<F: FnMut() -> bool>(secs: u64, mut f: F) -> bool { let end = Instant::now() + Duration::from_secs(secs); while Instant::now() < end { if f() { return true } tokio::time::sleep(Duration::from_millis(25)).await } f() }
/// Everything the hub pushed to client 1 for `key`, as bytes.
/// A client that reads its outbox on a thread of its own and keeps what it got (the hub's Outbox has only an async recv).
pub(crate) struct Tap(Arc<std::sync::Mutex<Vec<Value>>>);
impl Tap {
    pub(crate) fn new(hub: &Arc<Hub>, client: u64) -> Tap {
        let mut ob = hub.attach(client); let v = Arc::new(std::sync::Mutex::new(vec![])); let v2 = v.clone(); let h = tokio::runtime::Handle::current();
        std::thread::spawn(move || h.block_on(async move { while let Some(o) = ob.recv().await { if let Out::Value(x) = o { v2.lock().unwrap().push(x) } } }));
        Tap(v)
    }
    pub(crate) fn take(&self) -> Vec<Value> { std::mem::take(&mut *self.0.lock().unwrap()) }
    /// Until everything pushed to `client` before this has come here: its thread may be behind on a busy machine.
    async fn caught_up(&self, hub: &Arc<Hub>, client: u64) { hub.push(client, json!({"t":"mark"})); assert!(wait(20, || self.0.lock().unwrap().iter().any(|v| v["t"] == "mark")).await) }
}
fn drain(rx: &Tap, key: &str, acc: &mut Vec<u8>, resets: &mut Vec<Value>) {
    for v in rx.take() { if v["t"] == "term" && v["thread"] == key { acc.extend(frame::output(&v)); if v.get("reset").is_some() { resets.push(v["reset"].clone()) } } }
}

// One deadline for all output and the exit notification, even if bytes keep arriving.
// A leaked slave can keep output open long after the reaper collected the child.
#[cfg(unix)]
async fn collect_pty(mut sp: pty::Spawned) -> (String, i32) {
    let mut all = vec![];
    let code = tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(c) = sp.output.recv().await { all.extend(c) }
        (&mut sp.exit).await.expect("pty reaper stopped")
    }).await.unwrap_or_else(|_| {
        sp.pty.force();
        panic!("PTY {} timed out after 20s (exit: {:?}, {} bytes read)", sp.pty.pid, sp.exit.try_recv(), all.len())
    });
    (String::from_utf8_lossy(&all).into_owned(), code)
}

#[cfg(unix)] // stty, $!, pwd: a POSIX terminal
#[tokio::test] async fn a_program_on_a_pty_sees_a_terminal_and_its_exit_code() {
    let sp = pty::Pty::spawn("/bin/sh", &["-c".into(), "stty size; echo $TERM $COLORTERM; tput cols 2>/dev/null; exit 7".into()], "/tmp", 100, 30).unwrap();
    let (s, code) = collect_pty(sp).await;
    assert!(s.contains("30 100"), "{s}"); assert!(s.contains("xterm-256color truecolor"), "{s}"); assert_eq!(code, 7);
}
#[cfg(windows)]
#[tokio::test] async fn a_hangup_on_windows_ends_the_program_and_what_it_started() {
    let sp = pty::Pty::spawn("cmd.exe", &["/d".into(), "/c".into(), "ping -n 300 127.0.0.1".into()], "", 80, 24).unwrap();
    let pid = sp.pty.pid as u32; assert!(crate::plat::proc::alive(pid));
    tokio::time::sleep(Duration::from_millis(500)).await; sp.pty.hangup();
    assert!(tokio::time::timeout(Duration::from_secs(20), sp.exit).await.is_ok(), "the program ended");
    assert!(wait(10, || !crate::plat::proc::alive(pid)).await);
}
#[cfg(unix)] // stty, $!, pwd: a POSIX terminal
#[tokio::test] async fn a_hangup_ends_the_whole_process_group() {
    let sp = pty::Pty::spawn("/bin/sh", &["-c".into(), "sleep 300 & echo $!; wait".into()], "", 80, 24).unwrap();
    let (mut out, exit, p) = (sp.output, sp.exit, sp.pty); let mut all = vec![];
    tokio::time::timeout(Duration::from_secs(10), async {
        while !all.contains(&b'\n') { all.extend(out.recv().await.expect("shell exited before printing sleep pid")) }
        p.hangup();
        exit.await.unwrap();
    }).await.unwrap_or_else(|_| { p.force(); panic!("PTY {} timed out waiting for sleep pid or hangup", p.pid) });
    let child: i32 = String::from_utf8_lossy(&all).trim().parse().unwrap();
    assert!(wait(5, || !crate::plat::proc::alive(child as u32)).await, "the background sleep is still there");
}
#[tokio::test] async fn output_is_bounded_by_the_queue_not_memory() {
    // a flood the reader does not drain: the program blocks on its pty instead of us buffering without end
    let sp = pty::Pty::spawn("/bin/sh", &["-c".into(), "yes | head -c 200000000".into()], "", 80, 24).unwrap();
    let mut out = sp.output; tokio::time::sleep(Duration::from_millis(500)).await;
    let mut n = 0usize; while let Ok(c) = out.try_recv() { n += c.len() }
    assert!(n <= (64 + 1) * pty::CHUNK, "{n} bytes queued"); sp.pty.hangup();
}

#[cfg(unix)] // stty, $!, pwd: a POSIX terminal
#[tokio::test] async fn a_threads_shell_runs_in_its_folder_streams_bytes_and_takes_keys() {
    let (hub, _home, work) = hub_in("shell").await; let rx = Tap::new(&hub, 1);
    assert_eq!(rpc(&hub, "term.open", json!({"thread":"t1","cols":90,"rows":20})).await["ok"], true);
    let (mut all, mut rs) = (vec![], vec![]);
    assert_eq!(rpc(&hub, "term.input", json!({"thread":"t1","b":"pwd\n".bytes().collect::<Vec<u8>>()})).await["ok"], true);
    let w = crate::plat::fs::canonicalize(&work).unwrap().to_string_lossy().into_owned();
    assert!(wait(10, || { drain(&rx, "t1", &mut all, &mut rs); String::from_utf8_lossy(&all).contains(&w) }).await, "{}", String::from_utf8_lossy(&all));
    // reopening only takes the new size, and does not start a second shell
    rpc(&hub, "term.open", json!({"thread":"t1","cols":100,"rows":30})).await; assert_eq!(get(&hub).unwrap().shell_count().await, 1);
    rpc(&hub, "term.input", json!({"thread":"t1","b":"stty size\n".bytes().collect::<Vec<u8>>()})).await;
    assert!(wait(10, || { drain(&rx, "t1", &mut all, &mut rs); String::from_utf8_lossy(&all).contains("30 100") }).await, "{}", String::from_utf8_lossy(&all));
    rpc(&hub, "term.input", json!({"thread":"t1","b":"exit 3\n".bytes().collect::<Vec<u8>>()})).await;
    assert!(wait(10, || { drain(&rx, "t1", &mut all, &mut rs); String::from_utf8_lossy(&all).contains("[process exited 3]") }).await);
    assert!(wait(5, || get(&hub).map_or(false, |t| t.inner.try_lock().map_or(false, |g| g.shells.is_empty()))).await, "the shell is dropped once it exits");
}

#[tokio::test] async fn a_chat_terminal_runs_its_command_keeps_the_shell_and_the_agent_reads_it() {
    let (hub, home, _work) = hub_in("emb").await; let rx = Tap::new(&hub, 1);
    let (ok, o) = tools::call(&hub, "t1", "terminal_open", &json!({"command":"echo hello-term","title":"Greeter","cols":60,"rows":10})).await.unwrap();
    assert!(ok, "{o}"); let id = o["id"].as_str().unwrap().to_string(); assert_eq!((o["cols"].as_u64(), o["rows"].as_u64(), o["state"].as_str()), (Some(60), Some(10), Some("running")));
    // the entry is logged as an Act of tone term: "title\nCOLSxROWS\ncommand"
    let ev: Value = serde_json::from_str(&hub.store.get(hub.store.len() - 1).unwrap()).unwrap();
    assert_eq!((ev["$"].as_str(), ev["tone"].as_str(), ev["kind"].as_str(), ev["act"].as_str()), (Some("ActivityLogged"), Some("term"), Some("terminal"), Some(id.as_str())));
    assert_eq!(ev["summary"], "Greeter\n60x10\necho hello-term");
    // waitMs waits for the command to end (the mark makes it "done 0" while the shell stays open)
    let (ok, r) = tools::call(&hub, "t1", "terminal_read", &json!({"id":id,"waitMs":10000})).await.unwrap();
    let r = r.as_str().unwrap().to_string(); assert!(ok); assert!(r.contains("state=\"done 0\"") && r.contains("hello-term") && r.contains("title=\"Greeter\""), "{r}");
    assert!(!r.contains("7799"), "the mark never shows");
    // the shell is still there: type into it
    let (ok, o) = tools::call(&hub, "t1", "terminal_send", &json!({"id":id,"text":"echo second\r"})).await.unwrap(); assert!(ok && o["sent"] == 12, "{o}");
    let key = emb::key("t1", &id);
    assert!(wait(10, || { let mut s = String::new(); let t = get(&hub).unwrap(); if let Ok(g) = t.inner.try_lock() { if let Some(sc) = g.screens.get(&key) { s = emb::text(&sc.vt) } } s.contains("second") }).await);
    // a client that joins late gets the screen from a snapshot, as a reset to the terminal's size
    let (mut all, mut rs) = (vec![], vec![]); rx.take();
    assert_eq!(rpc(&hub, "term.snap", json!({"key":key})).await["ok"], true); assert!(wait(5, || { drain(&rx, &key, &mut all, &mut rs); !rs.is_empty() }).await);
    assert_eq!(rs, vec![json!([60, 10])]); assert!(String::from_utf8_lossy(&all).contains("hello-term"));
    // unknown terminal; send/close into nothing
    let (ok, o) = tools::call(&hub, "t1", "terminal_send", &json!({"id":"nope","text":"x"})).await.unwrap(); assert!(!ok && o["error"] == "no terminal nope in this thread");
    let (ok, o) = tools::call(&hub, "t1", "terminal_read", &json!({"id":"nope"})).await.unwrap(); assert!(!ok && o == "There is no such terminal in this thread.");
    // close hangs it up: stopped
    let (ok, o) = tools::call(&hub, "t1", "terminal_close", &json!({"id":id})).await.unwrap(); assert!(ok && o["state"] == "stopped");
    // the screen is also saved every 2 s while it runs (term/mod.rs `save_dirty`, its live state: "done 0" here), so a file is there before the hang-up's:
    // waited for is the one the end writes (Windows under load read the periodic one first, Nov 19)
    assert!(wait(10, || std::fs::read_to_string(home.join("terms").join(&*crate::plat::fs::file_name((&key).as_ref()))).map_or(false, |f| f.starts_with("60x10\tstopped\n") || f.starts_with("60x10\texited"))).await, "the last screen is written when the program exits");
    let f = std::fs::read_to_string(home.join("terms").join(&*crate::plat::fs::file_name((&key).as_ref()))).unwrap(); assert!(f.starts_with("60x10\tstopped\n") || f.starts_with("60x10\texited"), "{}", f.lines().next().unwrap());
}

#[tokio::test] async fn terminals_are_bounded_per_chat_and_inputs_by_size() {
    let (hub, _home, _work) = hub_in("bounds").await; let mut ids = vec![];
    for i in 0..MAX_PER_THREAD { let (ok, o) = tools::call(&hub, "t1", "terminal_open", &json!({"command":"sleep 60","title":format!("s{i}")})).await.unwrap(); assert!(ok, "{o}"); ids.push(o["id"].as_str().unwrap().to_string()) }
    let (ok, o) = tools::call(&hub, "t1", "terminal_open", &json!({"command":"sleep 60"})).await.unwrap(); assert!(!ok && o["error"].as_str().unwrap().contains("too many"), "{o}");
    let (ok, _) = tools::call(&hub, "t1", "terminal_open", &json!({"command":"  "})).await.unwrap(); assert!(!ok);
    let (ok, _) = tools::call(&hub, "t1", "terminal_send", &json!({"id":ids[0],"text":"x".repeat(MAX_INPUT + 1)})).await.unwrap(); assert!(!ok);
    for i in &ids { tools::call(&hub, "t1", "terminal_close", &json!({"id":i})).await.unwrap(); }
}

#[tokio::test] async fn a_copy_hub_runs_no_chat_terminal_but_logs_the_entry() {
    let (hub, home, _work) = hub_in("copy").await; let t = get(&hub).unwrap();
    let marker = home.join("copy-must-not-exist"); let cmd = format!("touch {}", marker.display());
    t.run_with(true, "x:t1:xcopy-1", "T", &home.to_string_lossy(), &cmd, 40, 5, false).await;
    t.run_with(true, "x:t1:xcopy-1", "T", &home.to_string_lossy(), &cmd, 40, 5, true).await;
    assert_eq!(t.shell_count().await, 0); assert!(!t.read_known("x:t1:xcopy-1").await); assert!(!marker.exists());
    // the person's own panel shell still opens, as in (TermOp is allowed on a copy)
    t.open_shell("t1", 80, 24).await; assert_eq!(t.shell_count().await, 1); t.kill("t1").await;
}
/// A terminal in a folder that does not answer says so and starts nothing; once the folder is back it opens, and there is one shell however many asked.
#[tokio::test] async fn a_terminal_in_a_silent_folder_says_so_and_holds_nobody() {
    use crate::files::reach::{ask, tests::{silence, WAIT}, Silent};
    let (hub, _home, work) = hub_in("silent").await; let t = get(&hub).unwrap(); let rx = Tap::new(&hub, 1); let dir = work.to_string_lossy().into_owned(); let words = Silent(dir.clone()).to_string();
    let quiet = silence(&dir); let t0 = Instant::now(); assert_eq!(rpc(&hub, "term.open", json!({"thread":"t1"})).await["ok"], true); assert!(t0.elapsed() < WAIT / 2, "the window's loop goes on: {:?}", t0.elapsed());
    let t0 = Instant::now(); let (a, b, c, _) = tokio::join!(t.open_shell("t1", 80, 24), t.new_shell("p1", &dir, 80, 24), t.run_with(false, "x:t1:s", "T", &dir, "true", 40, 5, false),
        async { tokio::time::sleep(Duration::from_millis(50)).await; assert!(t0.elapsed() < WAIT / 2, "the one thread of this test went on: {:?}", t0.elapsed()) });
    let _: ((), ()) = (a, c); assert_eq!(b.unwrap_err(), words); assert_eq!(t.shell_count().await, 0);
    let (mut got, mut resets) = (vec![], vec![]); assert!(wait(5, || { drain(&rx, "t1", &mut got, &mut resets); String::from_utf8_lossy(&got).contains(&words) }).await, "{}", String::from_utf8_lossy(&got));
    drop(quiet); while ask(&dir).await.is_err() { tokio::time::sleep(Duration::from_millis(5)).await }
    tokio::join!(t.open_shell("t1", 80, 24), t.open_shell("t1", 80, 24), t.open_shell("t1", 80, 24)); assert_eq!(t.shell_count().await, 1); t.kill("t1").await;
}
#[tokio::test] async fn dropping_a_terminal_ends_its_reader_and_a_program_that_ignores_the_hangup_is_killed() {
    let (hub, _home, _work) = hub_in("force").await; let t = get(&hub).unwrap();
    let (_, o) = tools::call(&hub, "t1", "terminal_open", &json!({"command":"trap '' HUP; echo up; while true; do sleep 1; done"})).await.unwrap(); let key = emb::key("t1", o["id"].as_str().unwrap());
    let pid = { assert!(wait(10, || t.inner.try_lock().map_or(false, |g| g.shells.contains_key(&key))).await); t.inner.lock().await.shells[&key].pid };
    tokio::time::sleep(Duration::from_millis(500)).await; t.kill(&key).await;
    // the module's own pty-wait thread reaps the shell; this test must never call waitpid itself (waitpid(-1) took other tests' children: their
    // Command::output() / tokio wait got ECHILD, so a project.add's `sh` failed and the side-by-side probe's child "had no child processes")
    assert!(wait(10, || !crate::plat::proc::alive(pid as u32)).await, "the shell that ignores the hangup is killed and reaped");
    assert!(wait(10, || t.inner.try_lock().map_or(false, |g| !g.shells.contains_key(&key))).await, "the shell is gone after the escalation to SIGKILL");
}

#[tokio::test] async fn a_flood_skips_a_client_that_does_not_read_keeps_it_and_snaps_it_when_it_catches_up() {
    let (hub, _home, _work) = hub_in("flood").await; hub.set_outbox_max(256 * 1024);
    let reader = Tap::new(&hub, 1);
    let mut stalled = hub.attach(2); // never read until we say so
    assert_eq!(rpc(&hub, "term.open", json!({"thread":"t1","cols":80,"rows":24})).await["ok"], true);
    // Long lines keep ConPTY's screen-buffer scroll count bounded while still overflowing the 128 KB half-outbox cap;
    // split FLOODDONE so the echoed command line never matches before the flood completes.
    rpc(&hub, "term.input", json!({"thread":"t1","b":"yes floodfloodfloodfloodfloodfloodfloodfloodfloodflood | head -c 4000000; printf 'FLOOD''DONE\\n'\n".bytes().collect::<Vec<u8>>()})).await;
    let t = get(&hub).unwrap();
    assert!(wait(90, || { reader.take(); t.inner.try_lock().map_or(false, |g| g.screens.get("t1").map_or(false, |sc| emb::text(&sc.vt).contains("FLOODDONE"))) }).await, "the flood ran to its end");
    assert!(hub.is_attached(2), "a skipped client is not dropped");
    assert!(hub.outbox_pending(2) <= 256 * 1024 + 4 * pty::CHUNK, "{} bytes pending", hub.outbox_pending(2));
    // it reads again: it gets a snapshot (a reset to the screen's size) and the stale mark is gone
    let got = tokio::spawn(async move { let mut resets = 0; while let Ok(Some(o)) = tokio::time::timeout(Duration::from_secs(5), stalled.recv()).await { if let Out::Value(v) = o { if v["t"] == "term" && v.get("reset").is_some() { resets += 1; break } } } resets });
    assert_eq!(got.await.unwrap(), 1, "one snapshot reached the client that caught up");
    hub.detach(2); // its reader is gone: a gone client is forgotten
    assert!(wait(5, || t.inner.try_lock().map_or(false, |g| g.skipped.is_empty())).await);
    rpc(&hub, "term.input", json!({"thread":"t1","b":"exit\n".bytes().collect::<Vec<u8>>()})).await;
}

#[test] fn on_a_copy_the_terminal_and_the_browser_answer_with_the_copy_refusal() {
    // (copy::on() is the process's switch: here the words the callers show are checked)
    assert_eq!(crate::copy::refusal("a terminal"), "backplane: a hub on a copied log (BACKPLANE_COPY=1) does not run a terminal");
    assert!(crate::proc::refusal_with(true, crate::proc::Kind::Terminal, "/bin/sh", None).is_some() && crate::proc::refusal_with(true, crate::proc::Kind::Browser, "/x/backplane-browser", None).is_some());
}

#[cfg(unix)]
#[tokio::test] async fn a_running_chat_terminal_is_on_disk_and_reads_back_stopped_after_the_hub_stops() {
    let (hub, home, _work) = hub_in("survive").await;
    let (_, o) = tools::call(&hub, "t1", "terminal_open", &json!({"command":"echo kept-$((6*7)); sleep 60","title":"K","cols":50,"rows":8})).await.unwrap();
    let key = emb::key("t1", o["id"].as_str().unwrap()); let t = get(&hub).unwrap();
    assert!(wait(10, || t.inner.try_lock().map_or(false, |g| g.screens.get(&key).map_or(false, |s| emb::text(&s.vt).contains("kept-42")))).await);
    t.save_dirty().await;
    let f = std::fs::read_to_string(home.join("terms").join(&*crate::plat::fs::file_name(key.as_ref()))).unwrap(); assert!(f.starts_with("50x8\trunning\n"), "{}", f.lines().next().unwrap());
    // a hub that starts again holds no screen: it reads the file, and a terminal that was running is stopped, its screen kept
    t.inner.lock().await.screens.remove(&key);
    let r = t.stream_read(&key, 0, None).await.unwrap(); assert_eq!(r["state"], "stopped"); assert_eq!((r["cols"].as_u64(), r["rows"].as_u64()), (Some(50), Some(8)));
    use base64::Engine; assert!(String::from_utf8_lossy(&base64::engine::general_purpose::STANDARD.decode(r["b"].as_str().unwrap()).unwrap()).contains("kept-42"));
    t.kill(&key).await;
}

/// Feature termChat: a phone opens a chat's own shell (`term.new {chat}`), the one the desktop's term.open shows, under the chat's key: it starts it,
/// or only resizes the one that runs. An unknown chat or room is refused, never a stray shell.
#[cfg(unix)]
#[tokio::test] async fn a_phone_opens_the_chats_own_shell_by_its_key() {
    let (hub, _home, _work) = hub_in("chat").await;
    let mut watch = std::collections::HashSet::new();
    let call = |m: &'static str, p: Value| { let hub = hub.clone(); async move { let mut w = std::collections::HashSet::new(); crate::data::term::call(&hub, 0, &mut w, m, &p).await.unwrap() } };
    let r = call("term.new", json!({"chat":"t1","cols":90,"rows":20})).await.unwrap();
    assert_eq!(r["key"], "t1", "{r}");
    let t = get(&hub).unwrap(); assert_eq!(t.shell_count().await, 1);
    let r = call("term.new", json!({"chat":"t1","cols":100,"rows":30})).await.unwrap();
    assert_eq!(r["key"], "t1"); assert_eq!(t.shell_count().await, 1, "a second open is the same shell");
    // the phone then writes and watches that key, as the desktop does
    assert!(crate::data::term::call(&hub, 0, &mut watch, "term.watch", &json!({"key":"t1"})).await.unwrap().is_ok());
    assert!(call("term.write", json!({"key":"t1","text":"true\n"})).await.is_ok());
    for bad in ["nope", "room:nope", "room:", "", "a b"] {
        assert_eq!(call("term.new", json!({"chat":bad})).await, Err(json!("unknown chat")), "{bad}");
    }
    assert_eq!(t.shell_count().await, 1, "nothing was started for them");
    // TERMS retains this hub after the test runtime stops. Reap its login shell first.
    t.kill("t1").await;
    assert!(wait(5, || t.inner.try_lock().is_ok_and(|g| g.shells.is_empty())).await, "chat shell did not exit");
}

#[cfg(unix)]
#[tokio::test]
async fn term_new_with_watch_subscribes_in_one_call_and_preserves_output_across_200_runs() {
    use base64::Engine;
    let (hub, _home, _work) = hub_in("one-ask").await;
    let t = get(&hub).unwrap();

    // 1. Older page (no watch: true) does not subscribe on term.new and gets no watched: true
    let mut old_watch = std::collections::HashSet::new();
    let r_old = crate::data::term::call(&hub, 0, &mut old_watch, "term.new", &json!({"chat":"t1","cols":80,"rows":24}))
        .await.unwrap().unwrap();
    assert_eq!(r_old["key"], "t1");
    assert!(r_old.get("watched").is_none(), "older callers must not see watched: {r_old}");
    assert!(!old_watch.contains("t1"));

    // 2. New page (watch: true) subscribes in one call and never loses or doubles bytes across 200 immediate-print runs
    let mut rx = hub.attach(1);
    let mut watch = std::collections::HashSet::new();
    for i in 0..200u32 {
        watch.clear();
        while rx.try_recv().is_ok() {}
        let (head, tail) = (format!("ONEASK_MARK_{i:03}"), "_END");
        let marker = format!("{head}{tail}");
        // Split the marker in the command so the PTY echo never contains `marker`; only the printed output line does.
        assert!(t.input("t1", format!("printf '\\n%s%s\\n' '{head}' '{tail}'\n").into_bytes()).await);
        let r = crate::data::term::call(&hub, 0, &mut watch, "term.new", &json!({"chat":"t1","cols":80,"rows":24,"watch":true}))
            .await.unwrap().unwrap();
        assert_eq!(r["watched"], true, "run {i}: {r}");
        assert!(watch.contains("t1"), "run {i}: watch must include t1");

        let mut held_g = r["g"].as_u64().unwrap_or(0);
        let mut held_o = r["o"].as_u64().unwrap_or(0);
        let mut buf = base64::engine::general_purpose::STANDARD.decode(r["b"].as_str().unwrap_or("")).unwrap();

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        while !String::from_utf8_lossy(&buf).lines().any(|l| l.trim() == marker) {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!left.is_zero(), "run {i}: marker {marker} lost (got {:?})", String::from_utf8_lossy(&buf));
            if let Ok(Some(crate::hub::Out::Value(v))) = tokio::time::timeout(left, rx.recv()).await {
                if let Some(p) = crate::data::term::push_of(&watch, &v) {
                    let bytes = base64::engine::general_purpose::STANDARD.decode(p["b"].as_str().unwrap_or("")).unwrap();
                    let g = p["g"].as_u64().unwrap_or(held_g);
                    let o = p["o"].as_u64().unwrap_or(held_o);
                    let fresh = if g == held_g && o < held_o {
                        let skip = (held_o - o) as usize;
                        if skip >= bytes.len() { &[][..] } else { &bytes[skip..] }
                    } else {
                        &bytes[..]
                    };
                    buf.extend_from_slice(fresh);
                    if g != held_g { held_g = g; held_o = o + bytes.len() as u64; }
                    else { held_o = held_o.max(o + bytes.len() as u64); }
                }
            }
        }
        // Drain any immediately queued frames so we catch any doubled emission
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        while let Ok(crate::hub::Out::Value(v)) = rx.try_recv() {
            if let Some(p) = crate::data::term::push_of(&watch, &v) {
                let bytes = base64::engine::general_purpose::STANDARD.decode(p["b"].as_str().unwrap_or("")).unwrap();
                let g = p["g"].as_u64().unwrap_or(held_g);
                let o = p["o"].as_u64().unwrap_or(held_o);
                let fresh = if g == held_g && o < held_o {
                    let skip = (held_o - o) as usize;
                    if skip >= bytes.len() { &[][..] } else { &bytes[skip..] }
                } else {
                    &bytes[..]
                };
                buf.extend_from_slice(fresh);
                if g != held_g { held_g = g; held_o = o + bytes.len() as u64; }
                else { held_o = held_o.max(o + bytes.len() as u64); }
            }
        }
        let text = String::from_utf8_lossy(&buf);
        // Count the printed output line (ignore echoed command `printf '%s\n' '...'`)
        let printed_lines = text.lines().filter(|l| l.trim() == marker).count();
        assert_eq!(printed_lines, 1, "run {i}: expected exactly 1 printed line for {marker}, got {printed_lines}");
    }

    t.kill("t1").await;
    assert!(wait(5, || t.inner.try_lock().is_ok_and(|g| g.shells.is_empty())).await, "chat shell did not exit");
}

#[cfg(unix)]
#[tokio::test]
async fn machine_terminal_streams_only_to_its_viewer_and_uses_the_remote_pty() {
    use crate::data::term::machine_owner;
    let (hub, home, _work) = hub_in("machine").await;
    let (owner, other) = (hub.fresh_client(), hub.fresh_client());
    let (tap, bystander) = (Tap::new(&hub, owner), Tap::new(&hub, other));
    let open = machine_owner(&hub, owner, "machine.term.new", &json!({"cols":80,"rows":20})).await.unwrap();
    let key = open["key"].as_str().unwrap();
    assert_eq!(open["state"], "running");
    let request = json!({"thread":key,"cols":61,"rows":11});
    assert!(machine_owner(&hub, other, "machine.term.read", &request).await.is_err());
    machine_owner(&hub, owner, "machine.term.resize", &request).await.unwrap();
    machine_owner(&hub, owner, "machine.term.write", &json!({"thread":key,"text":"stty size\n"})).await.unwrap();
    let mut bytes = Vec::new();
    assert!(wait(5, || {
        drain(&tap,key,&mut bytes,&mut Vec::new());
        String::from_utf8_lossy(&bytes).contains("11 61")
    }).await);
    assert!(bystander.take().iter().all(|f| f["thread"] != key));
    assert!(machine_owner(&hub, owner, "machine.term.write", &json!({"thread":key,"b":"!"})).await.is_err());
    let snap = machine_owner(&hub, owner, "machine.term.read", &request).await.unwrap();
    assert_eq!(snap["reset"], json!([61,11]));
    machine_owner(&hub, owner, "machine.term.stop", &request).await.unwrap();
    let snap = machine_owner(&hub, owner, "machine.term.read", &request).await.unwrap();
    assert_eq!(snap["state"], "stopped");
    assert!(!home.join("terms").join(crate::plat::fs::file_name(key).as_ref() as &str).exists());
    // Open before the old child's exit notifications drain. An old Stop, delayed
    // output or a disconnect from another viewer cannot affect this shell.
    let reopened = machine_owner(&hub, owner, "machine.term.new", &json!({"cols":49,"rows":13})).await.unwrap();
    let new_key = reopened["key"].as_str().unwrap();
    assert_ne!(new_key, key);
    machine_owner(&hub, owner, "machine.term.stop", &request).await.unwrap();
    let new_request = json!({"thread":new_key,"text":"stty size\n"});
    assert!(machine_owner(&hub, other, "machine.term.stop", &new_request).await.is_err());
    machine_owner(&hub, owner, "machine.term.write", &new_request).await.unwrap();
    let mut output = Vec::new();
    assert!(wait(5, || {
        drain(&tap,new_key,&mut output,&mut Vec::new());
        String::from_utf8_lossy(&output).contains("13 49")
    }).await);
    assert_eq!(machine_owner(&hub,owner,"machine.term.read",&new_request).await.unwrap()["state"], "running");
    get(&hub).unwrap().close_machine_shells(owner).await;
    assert_eq!(machine_owner(&hub,owner,"machine.term.read",&new_request).await.unwrap()["state"], "stopped");
    hub.detach(owner);
    hub.detach(other);
}

#[tokio::test]
async fn machine_signin_terminal_attaches_owner_only_and_detach_keeps_signin_running() {
    use crate::data::term::machine_owner;
    let (hub, _home, work) = hub_in("machine-signin").await;
    let t = get(&hub).unwrap();
    let (owner, other) = (hub.fresh_client(), hub.fresh_client());
    let (tap, bystander) = (Tap::new(&hub, owner), Tap::new(&hub, other));
    // Not running yet -> error
    assert!(machine_owner(&hub, owner, "machine.term.signin", &json!({"provider":"agy","cols":80,"rows":16})).await.is_err());
    // Unknown provider -> error
    assert!(machine_owner(&hub, owner, "machine.term.signin", &json!({"provider":"nope","cols":80,"rows":16})).await.is_err());
    // Start a quiet sign-in PTY for agy
    let key = crate::settings::accounts_there::key_of("agy");
    t.run_alone(&key, "Sign in to Antigravity", &work.to_string_lossy(), "/bin/sh", &["-c".into(), "echo MENU_READY; read line; echo GOT:$line; sleep 5".into()], 80, 16).await.unwrap();
    assert!(wait(10, || t.inner.try_lock().is_ok_and(|g| g.screens.get(&key).is_some_and(|sc| emb::text(&sc.vt).contains("MENU_READY")))).await);
    // Attach owner via machine.term.signin
    let attached = machine_owner(&hub, owner, "machine.term.signin", &json!({"provider":"agy","cols":80,"rows":16})).await.unwrap();
    assert_eq!(attached["key"], key);
    assert_eq!(attached["state"], "running");
    // Other client cannot read or write it
    assert!(machine_owner(&hub, other, "machine.term.read", &json!({"thread":key})).await.is_err());
    assert!(machine_owner(&hub, other, "machine.term.write", &json!({"thread":key,"text":"bad\n"})).await.is_err());
    // Owner writes input and receives live output; bystander receives nothing
    machine_owner(&hub, owner, "machine.term.write", &json!({"thread":key,"text":"hello\n"})).await.unwrap();
    let mut bytes = Vec::new();
    assert!(wait(5, || {
        drain(&tap, &key, &mut bytes, &mut Vec::new());
        String::from_utf8_lossy(&bytes).contains("GOT:hello")
    }).await);
    assert!(bystander.take().iter().all(|f| f["thread"] != key), "quiet sign-in bytes must never reach bystanders");
    // Detach via machine.term.stop: detaches owner without killing the sign-in process
    machine_owner(&hub, owner, "machine.term.stop", &json!({"thread":key})).await.unwrap();
    assert!(machine_owner(&hub, owner, "machine.term.read", &json!({"thread":key})).await.is_err(), "detached owner no longer owns it");
    assert!(t.screen(&key).await.is_some_and(|(_, _, running, _)| running), "sign-in PTY stays running after viewer detach");
    t.kill(&key).await;
    hub.detach(owner);
    hub.detach(other);
}

// ---- a snapshot taken in the middle of a sequence ----
/// Recorded from a pty (`ls --color`, `grep --color`, a coloured flood with 256 and true colour and wide characters), then a title, a character set, a string and a character of four bytes.
const CUT: &str = "drwxrwxr-x 4 1000 4096 12 \x1b[01;34m..\x1b[0m\r\n\x1b[35m\x1b[Knotes.txt\x1b[m\x1b[K\x1b[36m\x1b[K:\x1b[m\x1b[Kred \x1b[01;31m\x1b[Kfox\x1b[m\x1b[K\r\n\
\x1b[31m000000000\x1b[0m \x1b[4;38;5;197muickbro\x1b[0m \x1b[48;5;20m | \x1b[0m \x1b[38;2;95;135;0mcaf\u{e9}\x1b[0m \u{2502} \u{6f22}\u{5b57}\r\n\
\x1b]0;a title\x07\x1b]2;another\x1b\\\x1b(Bplain \x1bPq#1!12~\x1b\\\x1b_Ga=T;iVBO\x1b\\a\x1b^C\r\n$ \x1b^x\x1b[31mred\x1b[0m \x1b[?25l\u{1f600}\x1b[?2004h\x1b[?25h end\r\n\
\x1b[1;2;4;7;93;104mall \x1b[22;27mfewer \x1b[8mhidden\x1b[28;39m \x1b[48;5;250m\x1b[K\x1b[24;49mplain\r\n\x1b[41mred to the end\x1b[J";
/// What a person sees: the text with its colours and style, the title and the cursor.
fn sees(v: &Vt) -> (Vec<vt::VLine>, String, vt::VCur) { (v.lines(0), v.title().to_string(), v.cursor()) }

/// The hub's snapshots, each taken at every byte of the output, and what follows fed to a client's own emulator: the client shows what the hub does.
#[tokio::test] async fn a_snapshot_at_any_byte_and_the_output_after_it_look_as_the_hubs_screen() {
    use base64::Engine as _;
    let (hub, _home, _work) = hub_in("cut").await; let t = get(&hub).unwrap(); let out = CUT.as_bytes();
    let mut ob = hub.attach(1); let mut wrong = vec![];
    for cut in 0..=out.len() { for way in ["snap", "resize", "catch_up", "read"] {
        t.inner.lock().await.screens.insert("t1".into(), Screen::new("", Vt::new(80, 8), true, "running", 0, ""));
        t.fed("t1", 0, &out[..cut]).await; while ob.try_recv().is_ok() {}
        let mut client = Vt::new(1, 1);
        match way {
            "snap" => t.snap(1, "t1").await,
            "resize" => t.resize("t1", 90, 8).await,
            "catch_up" => { t.inner.lock().await.skipped.insert((1, "t1".into())); t.catch_up().await }
            _ => { let v = t.stream_read("t1", 0, None).await.unwrap(); assert_eq!(v["reset"], json!([80, 8])); client = Vt::new(80, 8); client.feed(&base64::engine::general_purpose::STANDARD.decode(v["b"].as_str().unwrap()).unwrap()) }
        }
        t.fed("t1", 0, &out[cut..]).await;
        while let Ok(Out::Value(v)) = ob.try_recv() { if let Some(r) = v["reset"].as_array() { client = Vt::new(r[0].as_u64().unwrap() as usize, r[1].as_u64().unwrap() as usize) } client.feed(&frame::output(&v)) }
        if sees(&client) != sees(&t.inner.lock().await.screens["t1"].vt) { wrong.push((way, cut)) }
    } }
    assert!(wrong.is_empty(), "{} of {} snapshots, the first {:?}", wrong.len(), 4 * (out.len() + 1), &wrong[..wrong.len().min(6)]);
}
/// `pending` brings a parser at rest to where this one is, for bytes of any kind: it says the same of itself, and what follows does the same.
#[test] fn what_is_pending_brings_another_parser_to_the_same_place() {
    for (s, want) in [("a", ""), ("a\x1b", "\x1b"), ("\x1b[", "\x1b["), ("\x1b[4;38;5;1", "\x1b[4;38;5;1"), ("\x1b[?20", "\x1b[?20"), ("\x1b[3 ", "\x1b[3 "), ("\x1b(", "\x1b("), ("\x1b]0;ti", "\x1b]0;ti"), ("\x1b]0;ti\x1b", "\x1b]0;ti\x1b"), ("\x1b^x", "\x1b^"), ("\x1b^x\x1b", "\x1b^\x1b"), ("\x1bPq#1", "\x1b_"), ("\x1b_G\x1b", "\x1b_\x1b"), ("\x1b[31m", "")] {
        let mut v = Vt::new(20, 3); v.feed(s.as_bytes()); assert_eq!(String::from_utf8(v.pending()).unwrap(), want, "{s:?}");
    }
    for c in ["\u{e9}", "\u{7ff}", "\u{800}", "\u{2502}", "\u{ffff}", "\u{10000}", "\u{1f600}", "\u{10ffff}"] { for n in 1..c.len() { let mut v = Vt::new(20, 3); v.feed(&c.as_bytes()[..n]); assert_eq!(v.pending(), &c.as_bytes()[..n], "{c:?}") } }
    let bits: &[&[u8]] = &[b"\x1b", b"[", b"]", b"0;", b";", b"38;5;1", b"?", b"25", b"h", b"m", b"H", b"\x1b\\", b"\x07", b"P", b"_", b"^", b"X", b"(", b" ", b"\x18", b"\r\n", b"text", "\u{6f22}\u{1f600}".as_bytes()];
    for seed in 1..=4000u64 {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)); let mut piece = |n: usize| { let mut o = vec![]; for _ in 0..n { if r.below(6) == 0 { o.push(r.next() as u8) } else { o.extend(bits[r.below(bits.len())]) } } o };
        let (head, tail) = (piece(12), piece(12));
        let mut a = Vt::new(20, 4); a.feed(&head); let p = a.pending();
        let mut b = Vt::new(20, 4); b.feed(&p); assert_eq!(b.pending(), p, "seed {seed} {head:?}");
        b.feed(&tail); a.feed(&tail); assert_eq!(a.pending(), b.pending(), "seed {seed} {head:?} {tail:?}");
    }
}
/// `style` sets on another emulator what is in force here, whatever was in force there, for any run of colour codes.
#[test] fn the_style_in_force_is_set_from_none() {
    for (s, want) in [("", ""), ("\x1b[31m", "\x1b[0;31m"), ("\x1b[1;2;4;7;8m", "\x1b[0;1;2;4;7;8m"), ("\x1b[97;40m", "\x1b[0;97;40m"), ("\x1b[38;5;15;48;5;16m", "\x1b[0;97;48;5;16m"), ("\x1b[38;2;0;0;0;48;2;255;254;1m", "\x1b[0;38;2;0;0;0;48;2;255;254;1m"), ("\x1b[1;31m\x1b[m", "")] {
        let mut v = Vt::new(20, 3); v.feed(s.as_bytes()); assert_eq!(String::from_utf8(v.style()).unwrap(), want, "{s:?}");
    }
    let one = |r: &mut Rng| match r.below(8) { 0 => format!("38;5;{}", r.below(256)), 1 => format!("48;5;{}", r.below(256)), 2 => format!("38;2;{};{};{}", r.below(256), r.below(256), r.below(256)), 3 => format!("48;2;{};{};{}", r.below(256), r.below(256), r.below(256)), _ => r.below(110).to_string() };
    for seed in 1..=4000u64 {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)); let mut code = |n: usize| (0..n).map(|_| format!("\x1b[{}m", one(&mut r))).collect::<String>();
        let (mut a, mut b) = (Vt::new(20, 3), Vt::new(20, 3)); a.feed(code(6).as_bytes()); let s = a.style();
        // the other one has a style of its own; an empty `style` comes after a snapshot, which ends in a reset
        b.feed(code(3).as_bytes()); b.feed(if s.is_empty() { b"\x1b[0m" } else { &s }); assert_eq!(b.style(), s, "seed {seed}");
        for v in [&mut a, &mut b] { v.feed(b"x\x1b[K") } assert_eq!(a.lines(0), b.lines(0), "seed {seed}");
    }
}
/// The file of a chat terminal's last screen has only the screen: nothing comes after it, so nothing may be left begun, and no colour in force.
#[tokio::test] async fn the_screen_on_disk_ends_with_nothing_begun_and_no_colour() {
    let (hub, _home, _work) = hub_in("cutfile").await; let t = get(&hub).unwrap(); let mut vt = Vt::new(80, 24); vt.feed(b"done \x1b[1;31;44m \x1b[m\x1b[7;32m\x1b]0;half a ti"); assert!(!vt.style().is_empty());
    let sc = Screen::new("", vt, true, "running", 0, ""); t.save("x:t1:cut", &sc);
    t.snap(1, "x:t1:cut").await; let g = t.inner.lock().await; let sc = &g.screens["x:t1:cut"]; assert!(sc.vt.pending().is_empty() && sc.vt.style().is_empty()); assert_eq!(emb::text(&sc.vt), "done  ", "a blank on blue is seen, so it is kept");
}

// ---- the forms a frame travels in (frame.rs) ----
fn screen_after(chunks: &[Value]) -> Vec<u8> { let mut vt = Vt::new(60, 12); for f in chunks { vt.feed(&frame::output(f)); } let mut s = emb::snap(&vt); s.extend(emb::text(&vt).into_bytes()); s }
/// xorshift: the same bytes every run
struct Rng(u64);
impl Rng { fn next(&mut self) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0 } fn below(&mut self, n: usize) -> usize { (self.next() % n as u64) as usize } }

/// Any output, cut anywhere (in an escape sequence, in a character, not UTF-8 at all): the wire's two forms give back every byte in order, and the same screen.
#[test] fn both_forms_of_random_output_give_the_same_bytes_and_the_same_screen() {
    let bits: &[&[u8]] = &[b"\x1b[31m", b"\x1b[H", b"\x1b[2J", b"\x1b[?1049h", b"\x1b[?1049l", b"\x1b[5;9H", b"\x1b]0;title\x07", b"\r\n", "\u{2502}\u{2588}\u{6f22}\u{1f600}".as_bytes(), b"plain text ", b"\xff\xfe\x80", b"\0\x07\t"];
    for seed in 1..=60u64 {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)); let mut out = vec![];
        while out.len() < 6000 { if r.below(4) == 0 { for _ in 0..r.below(40) { out.push(r.next() as u8) } } else { out.extend(bits[r.below(bits.len())]) } }
        let (mut numbers, mut text, mut at) = (vec![], vec![], 0);
        while at < out.len() {
            let n = (1 + r.below(700)).min(out.len() - at); let mut f = frame("t1", Some(4), &out[at..at + n], None); f.set("o", json!(at)); at += n;
            for view in [true, false] { for (t, to) in [(false, &mut numbers), (true, &mut text)] {
                let Out::Raw(b) = f.out(frame::Form::Packed { view, text: t }) else { panic!("packed") };
                let v = if view { crate::cbor::decode_view(&b) } else { crate::cbor::decode(&b) }.unwrap(); assert_eq!((v.get("s").is_some(), v.get("b").is_some()), (t, !t));
                if view { to.push(v) } else { assert_eq!(Some(&v), to.last(), "one value in either dictionary") }
            } }
        }
        for form in [&numbers, &text] { assert_eq!(form.iter().flat_map(frame::output).collect::<Vec<u8>>(), out, "seed {seed}"); }
        assert_eq!(screen_after(&numbers), screen_after(&text), "seed {seed}");
    }
}
/// A client that says nothing gets today's frame to the byte, and counts as much against its outbox.
#[test] fn a_client_that_says_nothing_gets_the_frame_as_it_always_was() {
    let mut f = frame("t1", Some(9), b"a\xff\0", Some((80, 24))); f.set("g", json!(7)); f.set("o", json!(12));
    let was = json!({"t":"term","thread":"t1","pid":9,"b":[97,255,0],"reset":[80,24],"g":7,"o":12});
    let Out::Value(v) = f.out(frame::Form::Numbers) else { panic!("a value") }; assert_eq!(v.to_string(), was.to_string());
    let Out::Raw(b) = f.out(frame::Form::Packed { view: true, text: false }) else { panic!("packed") }; assert_eq!(b, crate::cbor::encode_view(&was));
    let Out::Raw(b) = f.out(frame::Form::Packed { view: false, text: false }) else { panic!("packed") }; assert_eq!(b, crate::cbor::encode(&was));
    assert_eq!(f.counts(), crate::hub::frame_bytes(&was));
}
/// Counts, not times: a chunk is built once a form however many windows take it, never for nobody, and costs a window that reads text about a byte a byte.
#[tokio::test] async fn a_chunk_is_built_once_a_form_and_a_byte_of_text_is_a_byte_on_the_wire() {
    use frame::Form::*;
    let (hub, _home, _work) = hub_in("forms").await; let t = get(&hub).unwrap();
    t.inner.lock().await.screens.insert("t1".into(), Screen::new("", Vt::new(80, 24), true, "running", 0, ""));
    let chunk = b"the quick brown fox jumps over the lazy dog\r\n".repeat(80);
    let built = || frame::BUILT.with(|n| n.replace(0));
    built(); t.fed("t1", 0, &chunk).await; assert_eq!(built(), 0, "no client: no frame");
    let mut text: Vec<_> = (1..=3).map(|c| hub.attach_as(c, Packed { view: true, text: true })).collect();
    let mut old: Vec<_> = (4..=5).map(|c| hub.attach_as(c, Packed { view: true, text: false })).collect();
    let mut plain = hub.attach(6);
    t.fed("t1", 0, &chunk).await; assert_eq!(built(), 3, "six clients, three forms");
    let raw = |o: &mut crate::hub::Outbox| match o.try_recv() { Ok(Out::Raw(b)) => b, _ => panic!("one packed frame") };
    let (a, b): (Vec<_>, Vec<_>) = (text.iter_mut().map(raw).collect(), old.iter_mut().map(raw).collect());
    assert!(a.windows(2).all(|w| w[0] == w[1]) && b.windows(2).all(|w| w[0] == w[1]));
    assert!(a[0].len() <= chunk.len() + 80, "{} bytes on the wire for {} of output", a[0].len(), chunk.len());
    assert!(b[0].len() > chunk.len() * 19 / 10, "an old window's numbers: {}", b[0].len());
    let Ok(Out::Value(v)) = plain.try_recv() else { panic!("a value") }; assert_eq!(frame::output(&v), chunk); assert!(v["b"].is_array());
    // the same budget for every form: a slow client may fall as far behind as before
    t.fed("t1", 0, &chunk).await; for c in 1..=6 { assert_eq!(hub.outbox_pending(c), chunk.len() * 4 + 96) }
}
/// A phone's push is the same whichever form its socket took from the hub.
#[test] fn a_phones_push_is_the_same_from_either_form() {
    let watch = std::collections::HashSet::from(["t1".to_string()]); let mut f = frame("t1", Some(9), b"caf\xc3\xa9 \xff\0", Some((80, 24))); f.set("g", json!(7)); f.set("o", json!(12));
    let push = |o| { let Out::Value(v) = o else { panic!("a value") }; crate::data::term::push_of(&watch, &v).unwrap() };
    let (n, t) = (push(f.out(frame::Form::Numbers)), push(f.out(frame::Form::Text)));
    assert_eq!(n, t); assert_eq!(n["b"], "Y2Fmw6kg/wA="); assert_eq!((n["o"].as_u64(), n["g"].as_u64()), (Some(12), Some(7)));
}
/// What is there goes as one chunk, in order and no larger than a read; nothing is waited for.
#[tokio::test] async fn ready_output_is_joined_in_order_up_to_one_reads_size() {
    let (tx, mut out) = tokio::sync::mpsc::channel(64); let all: Vec<u8> = (0..40 * 4096u32).map(|i| (i % 251) as u8).collect();
    for c in all.chunks(4096) { tx.try_send(c.to_vec()).unwrap(); }
    let (mut got, mut next, mut chunks) = (vec![], out.try_recv().ok(), 0);
    while let Some(c) = next { let (c, rest) = join(c, &mut out); assert!(c.len() <= pty::CHUNK); chunks += 1; got.extend(c); next = rest.or_else(|| out.try_recv().ok()); }
    assert_eq!(got, all); assert_eq!(chunks, 3, "40 reads of 4 KB in three frames");
    assert_eq!(join(b"k".to_vec(), &mut out), (b"k".to_vec(), None), "a key's echo with nothing behind it goes as it is");
    tx.try_send(vec![1; pty::CHUNK]).unwrap(); assert_eq!(join(vec![2; pty::CHUNK], &mut out), (vec![2; pty::CHUNK], Some(vec![1; pty::CHUNK])));
}
/// A client that does not read costs no snapshot a chunk: none is built until its outbox can take one.
#[tokio::test] async fn a_stalled_client_costs_nothing_until_it_has_room() {
    let (hub, _home, _work) = hub_in("stalled").await; hub.set_outbox_max(64 * 1024); let t = get(&hub).unwrap();
    t.inner.lock().await.screens.insert("t1".into(), Screen::new("", Vt::new(80, 24), true, "running", 0, ""));
    let mut stalled = hub.attach(1); let chunk = vec![b'x'; 4096];
    while t.inner.lock().await.skipped.is_empty() { t.fed("t1", 0, &chunk).await }
    while hub.has_room(1, 0) == Some(true) { assert!(hub.push(1, json!({"t":"x"}))) }
    let built = || frame::BUILT.with(|n| n.replace(0));
    built(); for _ in 0..50 { t.fed("t1", 0, &chunk).await } assert_eq!(built(), 0, "nothing is built for a client that cannot take it");
    while stalled.try_recv().is_ok() {}
    t.catch_up().await; let Ok(Out::Value(v)) = stalled.try_recv() else { panic!("its snapshot") }; assert_eq!(v["reset"], json!([80, 24])); assert_eq!(v["o"], json!(t.inner.lock().await.screens["t1"].off));
}
/// A client that reads is waited for, so it misses nothing; one that was skipped, or is gone, holds nobody up, and a stalled one only for the time given.
#[tokio::test] async fn output_waits_for_a_client_that_reads_and_not_for_one_that_does_not() {
    let (hub, _home, _work) = hub_in("pace").await; hub.set_outbox_max(1 << 20); let t = get(&hub).unwrap(); let long = Duration::from_secs(20);
    t.inner.lock().await.screens.insert("t1".into(), Screen::new("", Vt::new(80, 24), true, "running", 0, ""));
    let mut ob = hub.attach(1); let chunk = vec![b'x'; 8192]; let total = 60 * chunk.len();
    let reader = tokio::spawn(async move { let mut n = 0; while n < total { let Some(Out::Value(v)) = ob.recv().await else { panic!("a frame") }; assert_eq!(v["o"], json!(n)); assert!(v.get("reset").is_none(), "skipped"); n += frame::output(&v).len(); tokio::time::sleep(Duration::from_millis(1)).await } ob });
    for _ in 0..60 { let _turn = t.pace("t1", chunk.len(), long).await; t.fed("t1", 0, &chunk).await }
    let _ob = tokio::time::timeout(long, reader).await.expect("it got every byte").unwrap();
    // it stops reading: the time given, once, and then it is marked and not waited for
    while hub.has_room(1, budget(chunk.len())) == Some(true) { t.fed("t1", 0, &chunk).await }
    let a = Instant::now(); drop(t.pace("t1", chunk.len(), Duration::from_millis(30)).await); assert!(a.elapsed() >= Duration::from_millis(30));
    // (a snapshot is smaller than a chunk: it is caught up with a few of those first, until its outbox takes none)
    for _ in 0..1000 { if !t.inner.lock().await.skipped.is_empty() { break } t.fed("t1", 0, &chunk).await }
    assert_eq!(t.inner.lock().await.skipped.len(), 1);
    assert!(tokio::time::timeout(Duration::from_secs(5), t.pace("t1", chunk.len(), long)).await.is_ok(), "a skipped client is not waited for");
    hub.detach(1); assert!(tokio::time::timeout(Duration::from_secs(5), t.pace("t1", chunk.len(), long)).await.is_ok(), "nor one that has gone");
}
/// Terminals that flood together share a client's room: it is skipped by none of them while it reads.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn terminals_that_print_together_do_not_fill_the_same_room() {
    let (hub, _home, _work) = hub_in("together").await; hub.set_outbox_max(1 << 20); let t = get(&hub).unwrap(); let chunk = vec![b'x'; 32768];
    for i in 0..8 { t.inner.lock().await.screens.insert(format!("t{i}"), Screen::new("", Vt::new(80, 24), true, "running", 0, "")); }
    let mut ob = hub.attach_as(1, frame::Form::Text);
    let reader = tokio::spawn(async move { let mut n = 0; while n < 8 * 10 * 32768 { let Some(Out::Value(v)) = ob.recv().await else { panic!("a frame") }; assert!(v.get("reset").is_none(), "skipped"); n += frame::output(&v).len(); tokio::time::sleep(Duration::from_millis(1)).await } });
    let floods: Vec<_> = (0..8).map(|i| { let (t, chunk, k) = (t.clone(), chunk.clone(), format!("t{i}")); tokio::spawn(async move { for _ in 0..10 { let _turn = t.pace(&k, chunk.len(), Duration::from_secs(20)).await; t.fed(&k, 0, &chunk).await } }) }).collect();
    for f in floods { f.await.unwrap() }
    tokio::time::timeout(Duration::from_secs(20), reader).await.expect("it got every byte").unwrap();
}
/// One old window holds a flood to what it can take; with nobody watching there is no limit.
#[tokio::test] async fn output_is_as_fast_as_its_slowest_kind_of_reader() {
    use frame::Form::*;
    let (hub, _home, _work) = hub_in("rate").await; let t = get(&hub).unwrap();
    assert_eq!(t.rate("t1").await, None); let _new = hub.attach_as(1, Packed { view: true, text: true }); assert_eq!(t.rate("t1").await, Some(RATE));
    let _phone = hub.attach_as(2, Text); assert_eq!(t.rate("t1").await, Some(RATE)); assert_eq!(t.rate("q:signin-claude").await, None, "a quiet terminal nobody is attached to");
    let _old = hub.attach_as(3, Packed { view: true, text: false }); assert_eq!(t.rate("t1").await, Some(RATE_NUMBERS));
}
/// A program that writes a few bytes at a time makes no more frames than the rate allows, and every byte is in them.
#[cfg(unix)]
#[tokio::test] async fn small_writes_are_bounded_in_frames() {
    assert_eq!(cost(1, RATE), cost(4096, RATE)); assert_eq!(cost(65536, RATE), 16 * cost(4096, RATE)); assert!(cost(1, RATE) < Duration::from_millis(1), "a key's echo is never ahead");
    let (hub, _home, work) = hub_in("small").await; let t = get(&hub).unwrap(); let mut ob = hub.attach_as(1, frame::Form::Text); let a = Instant::now();
    t.launch("t1", "/bin/sh", &["-c".into(), "yes | head -c 400000".into()], &work.to_string_lossy(), 80, 24, "", true).await.unwrap();
    let (mut out, mut frames) = (vec![], 0u32);
    while !String::from_utf8_lossy(&out[out.len().saturating_sub(40)..]).contains("[process exited 0]") {
        let o = tokio::time::timeout(Duration::from_secs(30), ob.recv()).await.expect("output"); let Some(Out::Value(v)) = o else { continue };
        if v["t"] == "term" && v.get("state").is_none() { assert_eq!(v["o"], json!(out.len())); out.extend(frame::output(&v)); frames += 1 }
    }
    assert_eq!(out.iter().filter(|&&b| b == b'y').count(), 200_000);
    let most = a.elapsed().as_micros() / cost(1, RATE).as_micros() + 8; assert!(u128::from(frames) <= most, "{frames} frames, {most} at the most");
}

// ---- a client's own account of what it gets ----
/// A client as the window is one: a snapshot replaces its screen, everything else is fed to it. It keeps its own account by the frames' offsets.
struct Seen { vt: Vt, last: (u64, usize, usize), held: u64, got: Vec<u8>, resets: usize, gap: bool, wrong: Vec<String> }
impl Seen {
    fn take(&mut self, v: &Value) {
        let (b, o) = (frame::output(v), v["o"].as_u64().unwrap());
        if let Some(r) = v["reset"].as_array() {
            if o < self.held { self.wrong.push(format!("a snapshot at {o} came after the output up to {}", self.held)) }
            self.vt = Vt::new(r[0].as_u64().unwrap() as usize, r[1].as_u64().unwrap() as usize); self.vt.feed(&b); self.held = o; self.last = (o, self.vt.cols(), self.vt.rows()); self.resets += 1; self.gap = false;
        } else if !b.is_empty() {
            if o < self.held { self.wrong.push(format!("output from {o} came twice, it had {}", self.held)) } else if o > self.held { self.gap = true }
            self.vt.feed(&b); self.held = o + b.len() as u64; self.got.extend(b);
        }
    }
}
/// A snapshot leaves in its turn: output read after it was made is sent after it. Sent before, it would be wiped from the window by the older screen.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_new_size_while_a_program_prints_loses_no_output() {
    let (hub, _home, _work) = hub_in("turns").await; let t = get(&hub).unwrap(); hub.set_outbox_max(1 << 30);
    t.inner.lock().await.screens.insert("t1".into(), Screen::new("", Vt::new(80, 24), true, "running", 0, ""));
    let mut ob = hub.attach_as(1, frame::Form::Text); let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let prints = { let (t, stop) = (t.clone(), stop.clone()); tokio::spawn(async move { let mut n = 0u64; while !stop.load(std::sync::atomic::Ordering::SeqCst) { t.fed("t1", 0, b"x").await; n += 1 } n }) };
    for i in 0..4000u16 { if i % 2 == 0 { t.resize("t1", 81 + i % 7, 24).await } else { t.snap(1, "t1").await } }
    stop.store(true, std::sync::atomic::Ordering::SeqCst); let printed = prints.await.unwrap();
    let mut c = Seen { vt: Vt::new(80, 24), last: (0, 0, 0), held: 0, got: vec![], resets: 0, gap: false, wrong: vec![] };
    while let Ok(f) = ob.try_recv() { if let Out::Value(v) = f { if v["thread"] == "t1" { c.take(&v) } } }
    assert!(c.wrong.is_empty(), "{} of {} snapshots, {printed} bytes printed; the first: {}", c.wrong.len(), c.resets, c.wrong[0]); assert_eq!(c.held, printed); assert!(printed > 100 && c.resets > 3000);
}

// ---- generated output, clients of every speed ----
/// Output as programs make it, cut and mixed at random. `resized`: only what a snapshot carries (no scroll region, no other screen, no other character set, no
/// line up to the right edge, no wide character half written over: see `emb::snap`), as every client is given one at each new size.
fn generated(r: &mut Rng, resized: bool, len: usize) -> Vec<u8> {
    const WORDS: &[&str] = &["plain ", "caf\u{e9} ", "\u{6f22}\u{5b57}", "\u{2502}\u{2588} ", "\u{1f600}", "0123456789 ", "x"];
    let line = if resized { "\r\n\x1b[2K" } else { "\r\n" }; let mut o = vec![];
    while o.len() < len {
        let mut p = String::new();
        match r.below(if resized { 9 } else { 14 }) {
            0..=3 => { p += line; for _ in 0..r.below(7) { if r.below(3) == 0 { p += &format!("\x1b[{}m", [0, 1, 4, 7, 31, 44, 97][r.below(7)]) } p += WORDS[r.below(7)] } }
            4 => p += &format!("\x1b[38;5;{};48;2;{};9;200m", r.below(256), r.below(256)),
            5 if resized => p += &format!("\x1b[{}H\x1b[2K{}", 1 + r.below(12), WORDS[r.below(7)]),
            5 => p += &format!("\x1b[{};{}H{}", 1 + r.below(12), 1 + r.below(20), WORDS[r.below(7)]),
            6 => p += ["\r\x1b[K", "\r\x1b[2L", "\r\x1b[M", "\x1b[H\x1b[J", "\x1b[?25l", "\x1b[?25h", "\r\x1b[3P"][r.below(if resized { 6 } else { 7 })],
            7 => p += &format!("\x1b]0;title {}\x07", r.below(99)),
            8 => p += &format!("\x1b[m{line}$ "),
            9 => p += ["\x1b[3;9r", "\x1b[r", "\x1b7", "\x1b8", "\x1b(0", "\x1b(B", "\x1b[4h", "\x1b[4l"][r.below(8)],
            10 => p += ["\x1b[?1049h", "\x1b[?1049l"][r.below(2)],
            11 => p += &"wide line ".repeat(1 + r.below(40)),
            12 => { for _ in 0..r.below(30) { o.push(r.next() as u8) } }
            _ => p += "\x1b_G;aGk=\x1b\\\x1bPq#1~\x1b\\",
        }
        // Ctrl-C: the output stops anywhere, the tty echoes it, a prompt follows
        let cut = if r.below(40) == 0 { r.below(p.len() + 1) } else { p.len() }; o.extend(&p.as_bytes()[..cut]);
        if cut < p.len() { if resized { o.extend(line.as_bytes()) } o.extend(format!("^C{line}$ ").as_bytes()) }
    }
    if !resized { o.extend(b"\x18\x1bc"); o.extend(generated(r, true, 3000)) } // what a snapshot leaves out is set back before the end
    o
}
/// What can be seen of a screen: a blank has no colour of its own, and those at the end of a line are not there.
fn drawn(v: &Vt) -> (Vec<Vec<(char, u32, u32, bool, bool)>>, String, vt::VCur) {
    let line = |l: &vt::VLine| { let mut o: Vec<_> = l.runs.iter().flat_map(|r| r.text.chars().map(move |c| if c == ' ' && !r.underline { (c, 0, r.bg, false, false) } else { (c, r.fg, r.bg, r.bold, r.underline) })).collect();
        while o.last() == Some(&(' ', 0, vt::DEFAULT_BG, false, false)) { o.pop(); } o };
    (v.lines(0).iter().map(line).collect(), v.title().to_string(), v.cursor())
}
/// One seed: a program's output through `flow` to four clients. What went wrong, if anything, and how many snapshots the one that stopped reading got.
async fn one_run(seed: u64, paced: bool, resized: bool) -> (Vec<String>, usize) {
    let (hub, _home, _work) = hub_in(&format!("gen{seed}{paced}{resized}")).await; hub.set_outbox_max(1_200_000);
    let t = Arc::new(Terms { hub: hub.clone(), inner: Default::default(), home: hub.cfg.home.clone(), shell: "/bin/sh".into(), pacing: Default::default(), paced });
    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)); let out = generated(&mut r, resized, 300_000); let total = out.len() as u64;
    t.inner.lock().await.screens.insert("t1".into(), Screen::new("", Vt::new(100, 24), true, "running", 0, ""));
    // a window that keeps up, an old one that reads numbers and keeps up, a slow one, and one that stops reading in the middle and comes back
    let stop = 40_000 + r.below(60_000) as u64; let end = Arc::new(std::sync::atomic::AtomicBool::new(false)); let mut seen = vec![]; let mut tasks = vec![];
    for (c, form) in [(1, frame::Form::Text), (2, frame::Form::Numbers), (3, frame::Form::Text), (4, frame::Form::Text)] {
        let mut ob = hub.attach_as(c, form); let me = Arc::new(std::sync::Mutex::new(Seen { vt: Vt::new(100, 24), last: (0, 0, 0), held: 0, got: vec![], resets: 0, gap: false, wrong: vec![] })); seen.push(me.clone()); let end = end.clone();
        tasks.push(tokio::spawn(async move { while let Some(f) = ob.recv().await {
            if let Out::Value(v) = f { if v["thread"] == "t1" { me.lock().unwrap().take(&v) } }
            if c == 3 { tokio::time::sleep(Duration::from_millis(4)).await }
            if c == 4 && me.lock().unwrap().held > stop { while !end.load(std::sync::atomic::Ordering::SeqCst) { tokio::time::sleep(Duration::from_millis(2)).await } }
        } }));
    }
    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
    let flow = { let t = t.clone(); tokio::spawn(async move { t.flow("t1", 0, &mut rx).await }) };
    let sizes = { let t = t.clone(); let mut r = Rng(seed ^ 0x5DEECE66D); let keeps = seen[0].clone(); tokio::spawn(async move { if resized { for i in 1..=6u64 {
        while keeps.lock().unwrap().held < total * i / 8 { tokio::time::sleep(Duration::from_micros(200)).await }
        t.resize("t1", 100 + r.below(60) as u16, 14 + r.below(26) as u16).await } } }) };
    let (mut at, mut stuck) = (0, false);
    while at < out.len() && !stuck {
        let n = (1 + if r.below(4) == 0 { r.below(9000) } else { r.below(300) }).min(out.len() - at); tx.send(out[at..at + n].to_vec()).await.unwrap(); at += n;
        if r.below(60) == 0 { tokio::time::sleep(Duration::from_micros(r.below(3000) as u64)).await }
        // the program is held until the two that keep up have all but 100 KB of it (more than one frame, less than makes the hub skip them): whether they are skipped is then no matter of how busy the machine is
        let a = Instant::now(); while seen[..2].iter().any(|s| s.lock().unwrap().held + 100_000 < at as u64) { if a.elapsed() > Duration::from_secs(20) { stuck = true; break } tokio::time::sleep(Duration::from_micros(300)).await }
    }
    drop(tx); let mut wrong = vec![]; if stuck { wrong.push("a client that reads got no more output".to_string()) }
    if tokio::time::timeout(Duration::from_secs(20), flow).await.is_err() { wrong.push("the output never ended".into()) }
    let _ = tokio::time::timeout(Duration::from_secs(20), sizes).await; end.store(true, std::sync::atomic::Ordering::SeqCst);
    // the last new size may come after the last byte: its snapshot counts too
    let size = { let g = t.inner.lock().await; let v = &g.screens["t1"].vt; (v.cols(), v.rows()) };
    let done = |s: &Seen| s.held == total && !s.gap && (s.vt.cols(), s.vt.rows()) == size;
    let a = Instant::now(); while !seen.iter().all(|s| done(&s.lock().unwrap())) && a.elapsed() < Duration::from_secs(20) { t.catch_up().await; tokio::time::sleep(Duration::from_millis(5)).await }
    let g = t.inner.lock().await; let sc = &g.screens["t1"]; assert_eq!(sc.off, total);
    for (i, s) in seen.iter().enumerate() { let s = s.lock().unwrap(); let who = ["keeps up", "old, keeps up", "slow", "stops and comes back"][i];
        wrong.extend(s.wrong.iter().take(3).map(|w| format!("{who}: {w}")));
        if !done(&s) { wrong.push(format!("{who}: it has {} of {total}, gap {}, at {}x{} and not {size:?}", s.held, s.gap, s.vt.cols(), s.vt.rows())) } else if drawn(&s.vt) != drawn(&sc.vt) { let (c, h) = (drawn(&s.vt), drawn(&sc.vt)); let row = c.0.iter().zip(&h.0).position(|(a, b)| a != b); let line = |l: &[(char, u32, u32, bool, bool)]| l.iter().map(|x| x.0).collect::<String>();
            wrong.push(format!("{who}: another screen than the hub's since the snapshot (offset, columns, rows) {:?}: cursor {:?} and {:?}, title {:?} and {:?}, row {row:?}{}", s.last, c.2, h.2, c.1, h.1, row.map_or(String::new(), |r| format!(" {:?} and {:?}", line(&c.0[r]), line(&h.0[r]))))) }
        if i < 2 && s.got != out { wrong.push(format!("{who}: not every byte in order ({} of {total})", s.got.len())) }
    }
    for x in tasks { x.abort() }
    let n = seen[3].lock().unwrap().resets; (wrong, n)
}
/// Every client ends with the hub's screen, and one that keeps up gets every byte in order: seeds 1 to 12, or TERM_SEEDS=<from>-<to> (one number twice repeats a failure's output). Paced and not, resized and not.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn every_client_ends_with_the_hubs_screen_whatever_is_printed() {
    let (from, to) = std::env::var("TERM_SEEDS").ok().and_then(|v| { let (a, b) = v.split_once('-')?; Some((a.parse().ok()?, b.parse().ok()?)) }).unwrap_or((1u64, 12u64));
    let (mut bad, mut snaps) = (vec![], 0);
    for seed in from..=to { let (paced, resized) = (seed % 3 != 0, seed % 2 == 0); let (w, n) = one_run(seed, paced, resized).await; snaps += n; if !w.is_empty() { bad.push(format!("seed {seed} (paced {paced}, resized {resized}): {}", w.join("; "))); if bad.len() == 5 { break } } }
    assert!(bad.is_empty(), "{} seeds (of {from} to {to}, it stops at 5):\n{}", bad.len(), bad.join("\n")); assert!(snaps > 0, "the client that stopped reading was never behind");
}
#[test] fn only_a_zero_turns_pacing_off() { assert!(!pacing_on(Some("0"))); for v in [None, Some(""), Some("1"), Some("no")] { assert!(pacing_on(v), "{v:?}") } }

/// A lost terminal runs on for nobody, goes to a window that names it over the same link and to no other, and ends when its time is over.
#[tokio::test]
async fn a_kept_terminal_waits_for_its_link_and_then_ends() {
    use crate::data::term::machine_owner;
    let (hub, _home, _work) = hub_in("kept").await; let t = get(&hub).unwrap();
    let (first, later, other) = (hub.fresh_client(), hub.fresh_client(), hub.fresh_client()); let _tap = Tap::new(&hub, first);
    let new = async || machine_owner(&hub, first, "machine.term.new", &json!({"cols":80,"rows":20})).await.unwrap()["key"].as_str().unwrap().to_string();
    let (key, forgotten) = (new().await, new().await);
    let id = |k: &str| machine_id(k).unwrap(); assert!(id(&key) > 1 << 32 && id(&forgotten).abs_diff(id(&key)) > 1 << 32, "not a number one can guess: {key} {forgotten}");
    machine_owner(&hub, first, "machine.term.write", &json!({"thread":key,"text":"n=41\n"})).await.unwrap();
    t.lose_machine_shells(first, "p1").await; hub.detach(first);
    let (tap, bystander) = (Tap::new(&hub, later), Tap::new(&hub, other));
    let read = json!({"thread":key}); let closed = machine_owner(&hub, other, "machine.term.read", &json!({"thread":"rterm:1"})).await.unwrap_err();
    t.take_over(other, "p2", &key).await; assert_eq!(machine_owner(&hub, other, "machine.term.read", &read).await.unwrap_err(), closed, "another link hears nothing of it");
    t.take_over(later, "p1", &key).await;
    t.kill_if(&key, true).await; // a pending expiry from before takeover
    let r = machine_owner(&hub, later, "machine.term.read", &read).await.unwrap();
    assert_eq!((r["state"].as_str(), r["reset"].clone()), (Some("running"), json!([80,20])));
    t.take_over(other, "p1", &key).await; assert!(machine_owner(&hub, other, "machine.term.read", &read).await.is_err(), "it has a window");
    machine_owner(&hub, later, "machine.term.write", &json!({"thread":key,"text":"echo is $((n+1))\n"})).await.unwrap();
    let mut b = vec![]; assert!(wait(5, || { drain(&tap, &key, &mut b, &mut vec![]); String::from_utf8_lossy(&b).contains("is 42") }).await);
    for _ in 0..KEPT { t.age().await }
    t.take_over(later, "p1", &forgotten).await; assert!(machine_owner(&hub, later, "machine.term.read", &json!({"thread":forgotten})).await.is_err(), "its time is over");
    assert!(wait(5, || t.inner.try_lock().is_ok_and(|g| !g.shells.contains_key(&forgotten) && g.shells.contains_key(&key))).await);
    assert!(bystander.take().iter().all(|f| f["t"] != "term"), "its end is told to nobody else");
    t.close_machine_shells(later).await;
}
/// With every place taken a new terminal ends the longest lost one, and is refused when none is lost.
#[tokio::test]
async fn a_kept_terminal_makes_room_the_longest_lost_first() {
    let (hub, _home, _work) = hub_in("kept-full").await; let t = get(&hub).unwrap(); let c = hub.fresh_client(); let d = hub.fresh_client(); let (_a, _b) = (Tap::new(&hub, c), Tap::new(&hub, d));
    let old = t.new_machine_shell(c, 80, 20).await.unwrap(); t.lose_machine_shells(c, "p").await; t.age().await;
    let young = t.new_machine_shell(c, 80, 20).await.unwrap(); t.lose_machine_shells(c, "p").await;
    for _ in 2..MAX_SHELLS { t.new_machine_shell(d, 80, 20).await.unwrap(); }
    t.new_machine_shell(d, 80, 20).await.unwrap();
    { let g = t.inner.lock().await; assert!(!g.shells.contains_key(&old) && g.shells.contains_key(&young) && g.shells.len() == MAX_SHELLS); }
    t.new_machine_shell(d, 80, 20).await.unwrap(); assert!(t.new_machine_shell(d, 80, 20).await.is_err());
    t.close_machine_shells(d).await;
}

#[tokio::test]
async fn a_saved_screen_cannot_accept_input() {
    let (hub, home, _work) = hub_in("closed-input").await;
    let key = emb::key("t1", "old");
    std::fs::write(home.join("terms").join(&*crate::plat::fs::file_name(&key)), b"80x24\tstopped\nhello").unwrap();
    assert!(get(&hub).unwrap().read_known(&key).await);
    let (ok, reply) = tools::call(&hub, "t1", "terminal_send", &json!({"id":"old","text":"x"})).await.unwrap();
    assert!(!ok && reply["error"].is_string() && reply.get("sent").is_none());
    assert_eq!(rpc(&hub, "term.input", json!({"thread":key,"b":[120]})).await["ok"], false);
}

/// Delete closes the terminals open in the thread, its panel's shell and its chat terminals, once it is saved; its confirm has counted them. Another thread's go on, and a Delete that was not saved closes nothing.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")] async fn deleting_a_thread_closes_its_terminals_and_no_others_and_only_once_it_is_saved() {
    let (hub, _home, _work) = hub_in("delete").await; crate::commands::start(hub.clone()); let t = get(&hub).unwrap();
    hub.commit(&json!({"$":"ThreadCreated","id":"t2","project":"p1","title":"U","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000001})).await.unwrap();
    for th in ["t1", "t2"] { rpc(&hub, "term.open", json!({"thread":th,"cols":80,"rows":20})).await; tools::call(&hub, th, "terminal_open", &json!({"command":"sleep 120","title":"K","cols":50,"rows":8})).await.unwrap(); }
    async fn pids(t: &Terms, th: &str) -> Vec<i32> { let g = t.inner.lock().await; of_threads(&g).filter(|(x, _)| *x == th).map(|(_, k)| g.shells[k].pid).collect() } let alive = |p: &i32| unsafe { libc::kill(*p, 0) == 0 };
    let (one, two) = (pids(&t, "t1").await, pids(&t, "t2").await); assert_eq!((one.len(), two.len()), (2, 2));
    let mut info = json!({}); for _ in 0..200 { info = hub.info_frame()["info"].clone(); if open_in(&info, "t2") == 2 { break } tokio::time::sleep(Duration::from_millis(25)).await } assert_eq!((open_in(&info, "t1"), open_in(&info, "t2"), open_in(&info, "t3")), (2, 2, 0));
    hub.fail_writes.store(true, std::sync::atomic::Ordering::Relaxed); assert_eq!(rpc(&hub, "thread.delete", json!({"thread":"t1"})).await["ok"], false); hub.fail_writes.store(false, std::sync::atomic::Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(500)).await; assert!(one.iter().all(alive), "not deleted, not closed"); assert_eq!(t.shell_count().await, 4);
    assert_eq!(rpc(&hub, "thread.delete", json!({"thread":"t1"})).await["ok"], true);
    assert!(wait(20, || !one.iter().any(alive)).await, "they ended"); assert!(two.iter().all(alive), "another thread's go on"); assert!(wait(5, || t.inner.try_lock().map_or(false, |g| g.shells.len() == 2)).await);
    for _ in 0..200 { info = hub.info_frame()["info"].clone(); if open_in(&info, "t1") == 0 { break } tokio::time::sleep(Duration::from_millis(25)).await } assert_eq!((open_in(&info, "t1"), open_in(&info, "t2")), (0, 2));
    assert_eq!(serde_json::from_str::<Value>(info["rail.term"].as_str().unwrap()).unwrap(), json!({"t2":"run"}));
    t.close_thread("t2").await; assert!(wait(20, || !two.iter().any(alive)).await);
    assert!(wait(5, || {
        let info = hub.info_frame();
        info["info"]["term.open"].is_null() && info["info"]["rail.term"].is_null()
    }).await, "the rail and counts clear together after the last thread closes");
}

// ---- a new size keeps the older lines ----
/// Every row a client can reach, oldest first: what scrolled away and the screen, the empty rows at the end left out.
fn reach(v: &Vt) -> Vec<String> {
    let text = |l: &vt::VLine| l.runs.iter().map(|r| r.text.as_str()).collect::<String>().trim_end().to_string();
    let mut o: Vec<String> = (1..=v.history()).rev().map(|n| text(&v.lines(n)[0])).chain(v.lines(0).iter().map(text)).collect();
    while o.last().is_some_and(|l| l.is_empty()) { o.pop(); } o
}
/// A window: its own emulator, and the bytes of each snapshot it was sent.
struct Window { hub: Arc<Hub>, client: u64, rx: Tap, vt: Vt, snaps: Vec<usize>,
    /// the same on an iPhone, which keeps its older lines when a snapshot comes
    phone: Vt }
impl Window {
    fn new(hub: &Arc<Hub>, client: u64) -> Window { Window { hub: hub.clone(), client, rx: Tap::new(hub, client), vt: Vt::new(80, 24), snaps: vec![], phone: Vt::new(80, 24) } }
    async fn read(&mut self) { self.rx.caught_up(&self.hub, self.client).await; for v in self.rx.take() { if v["t"] != "term" || v["thread"] != "t1" { continue } let b = frame::output(&v);
        if let Some(r) = v["reset"].as_array() { let (c, r) = (r[0].as_u64().unwrap() as usize, r[1].as_u64().unwrap() as usize); self.vt = Vt::new(c, r); self.phone = Vt::keeping(&self.phone, c, r); self.snaps.push(b.len()) }
        self.vt.feed(&b); self.phone.feed(&b) } }
}
async fn screen_of(t: &Terms, cols: usize, rows: usize, out: &str) { t.inner.lock().await.screens.insert("t1".into(), Screen::new("", Vt::new(cols, rows), true, "running", 0, "")); t.fed("t1", 0, out.as_bytes()).await }
fn sixty() -> (String, Vec<String>) { let l: Vec<String> = (1..=60).map(|i| format!("line {i}")).collect(); (l.join("\r\n") + "\r\n$ ", l.into_iter().chain(["$".to_string()]).collect()) }
/// Longer than a size rests before its older lines go out, and on a busy machine until they have: `whole`'s own time begins only when its task first runs.
/// Under a full-screen program they wait for its end.
async fn rest(t: &Terms) {
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(wait(20, || t.inner.try_lock().is_ok_and(|g| g.screens.get("t1").is_none_or(|sc| !sc.owes || sc.vt.alt()))).await, "the older lines never went out");
}

#[tokio::test] async fn older_lines_outlive_every_new_size_once_and_in_order() {
    let (hub, _home, _work) = hub_in("sizes").await; let t = get(&hub).unwrap(); let mut w = Window::new(&hub, 1); let (out, want) = sixty();
    screen_of(&t, 47, 33, &out).await;
    // turned, back, a keyboard, back, both at once
    for (c, r) in [(36, 33), (47, 33), (47, 16), (47, 33), (100, 12), (47, 40), (47, 90)] {
        t.resize("t1", c, r).await; rest(&t).await; w.read().await;
        assert_eq!(reach(&w.vt), want, "{c}x{r}"); assert_eq!(reach(&w.phone), want, "an iPhone at {c}x{r}");
        assert_eq!(reach(&t.inner.lock().await.screens["t1"].vt), want, "the hub's own at {c}x{r}");
        // the prompt is on the last row again, not halfway up with nothing below it
        if !cfg!(windows) && r < 61 { assert_eq!(w.vt.cursor().y + 1, r as usize, "{c}x{r}"); }
        tokio::time::sleep(CALM).await;
    }
    // who opens it later has them too
    t.snap(1, "t1").await; rest(&t).await; w.read().await; assert_eq!(reach(&w.vt), want, "opened again"); assert_eq!(reach(&w.phone), want, "opened again on an iPhone");
}
/// An agent's own screen: a box at the end with the cursor in it, and rows below the cursor. None of them is cut, and the box is at the bottom again.
#[cfg(not(windows))]
#[test] fn rows_below_the_cursor_keep_their_place_at_the_end() {
    let (out, mut want) = sixty(); let mut v = Vt::new(47, 33); v.feed(format!("{}+--+\r\n|ask|\r\n+--+\r\nstate\x1b[2A", out.trim_end_matches("$ ")).as_bytes());
    want.pop(); want.extend(["+--+", "|ask|", "+--+", "state"].map(String::from));
    for (c, r) in [(47, 16), (47, 33), (36, 12), (47, 40), (47, 16), (47, 33)] { v.resize(c, r); assert_eq!(reach(&v), want, "{c}x{r}"); assert_eq!(v.cursor().y + 3, r, "{c}x{r}"); assert_eq!(v.lines(0)[r - 1].runs[0].text, "state") }
    // lower than what is below the cursor: the cursor's row stays
    v.resize(47, 2); assert_eq!(v.cursor().y, 0); assert_eq!(v.lines(0)[0].runs[0].text, "|ask|");
}
#[tokio::test] async fn a_full_screen_program_gets_no_older_lines_and_they_are_back_after_it() {
    let (hub, _home, _work) = hub_in("alt").await; let t = get(&hub).unwrap(); let mut w = Window::new(&hub, 1); let (out, want) = sixty();
    screen_of(&t, 47, 33, &out).await; t.fed("t1", 0, b"\x1b[?1049h\x1b[H\x1b[2Jvim").await;
    for (c, r) in [(47, 16), (60, 20)] { t.resize("t1", c, r).await; rest(&t).await; }
    t.snap(1, "t1").await; rest(&t).await; w.read().await;
    assert!(w.vt.alt()); assert_eq!(w.vt.history(), 0); assert_eq!(reach(&w.vt), ["vim"]);
    assert_eq!(w.snaps.len(), 3, "one for each size and one asked for"); assert!(w.snaps.iter().all(|n| *n < 400), "{:?}", w.snaps);
    t.fed("t1", 0, b"\x1b[?1049l").await; rest(&t).await; w.read().await;
    assert!(!w.vt.alt()); assert_eq!(reach(&w.vt), want); assert_eq!(reach(&w.phone), want); assert_eq!(w.snaps.len(), 4);
    // a program that ends with no new size in between costs nothing
    t.fed("t1", 0, b"\x1b[?1049hless\x1b[?1049l").await; rest(&t).await; w.read().await; assert_eq!(w.snaps.len(), 4);
}
#[tokio::test] async fn older_lines_are_bounded_in_rows_and_bytes() {
    let (hub, _home, _work) = hub_in("bound").await; let t = get(&hub).unwrap(); let mut w = Window::new(&hub, 1);
    let plain: String = (1..=1900).map(|i| format!("line {i}\r\n")).collect(); screen_of(&t, 80, 24, &plain).await;
    t.snap(1, "t1").await; rest(&t).await; w.read().await; assert_eq!(w.vt.history(), emb::PAST_ROWS); assert_eq!(reach(&w.vt).last().unwrap(), "line 1900");
    let loud: String = (1..=1900).map(|i| (0..70).map(|c| format!("\x1b[38;2;{};{c};1mx", i % 250)).collect::<String>() + "\r\n").collect(); screen_of(&t, 80, 24, &loud).await;
    t.snap(1, "t1").await; rest(&t).await; w.read().await; let n = *w.snaps.last().unwrap();
    assert!(w.vt.history() > 20 && w.vt.history() < 200, "{}", w.vt.history());
    let screen = emb::live(&t.inner.lock().await.screens["t1"].vt).len(); assert!(n - screen <= emb::PAST_BYTES + 40, "{n} bytes, {screen} of them the screen");
}
/// A window's edge dragged for a second, and two windows that each want their own size: the older lines go out once, not with every step.
#[tokio::test] async fn a_drag_and_two_windows_of_two_sizes_do_not_send_the_older_lines_again_and_again() {
    let (hub, _home, _work) = hub_in("two").await; let t = get(&hub).unwrap(); let (mut a, mut b) = (Window::new(&hub, 1), Window::new(&hub, 2));
    let long: String = (1..=1500).map(|i| format!("a line with some words in it {i}\r\n")).collect(); screen_of(&t, 80, 24, &long).await;
    let big = |w: &Window| (w.snaps.len(), w.snaps.iter().filter(|n| **n > 20_000).count());
    // (a step that took longer than a size rests, on a busy machine, may send them as well)
    let mut late = 0; for i in 0..10 { t.resize("t1", 81 + i, 24).await; let from = std::time::Instant::now(); tokio::time::sleep(Duration::from_millis(100)).await; if from.elapsed() >= REST { late += 1 } }
    rest(&t).await; a.read().await; b.read().await; let ((all, lines), other) = (big(&a), big(&b)); assert_eq!((all, lines), other); assert!(all == 10 + lines && (1..=1 + late).contains(&lines), "ten steps, then the lines once: {lines} of {all}, {late} late");
    println!("snapshots for ten sizes in a second: {} bytes in {}", a.snaps.iter().sum::<usize>(), a.snaps.len());
    // a slow line: each window takes its own size back 200 ms after the other took its own
    tokio::time::sleep(CALM).await; a.snaps.clear();
    let mut late = 0; for i in 0..40 { t.resize("t1", if i % 2 == 0 { 50 } else { 90 }, 24).await; let from = std::time::Instant::now(); tokio::time::sleep(Duration::from_millis(200)).await; if from.elapsed() >= 2 * REST { late += 1 } }
    a.read().await; let (all, lines) = big(&a); assert!(lines <= 2 + late, "{lines} of {all}, {late} late");
    tokio::time::sleep(CALM).await; rest(&t).await; a.read().await; assert!(big(&a).1 <= 3 + late && a.vt.history() == emb::PAST_ROWS, "and they are there once it is quiet");
}

// ---- the same on every client ----
/// The snapshots and output this hub really sends, and what must stand on a client's screen and above it after them: test/mobile/term_snapshot_cases.json.
/// The iPhone's (VtTests.swift), Android's (VtTest.kt), the window's (screens/term.rs) and the web's (terminal-snapshots.test.ts) emulators are fed the same file.
struct Golden { hub: Arc<Hub>, t: Arc<Terms>, rx: Tap, vt: Vt, phone: Vt, steps: Vec<Value>, cases: Vec<Value> }
impl Golden {
    async fn start(&mut self, cols: usize, rows: usize, out: &[u8]) {
        rest(&self.t).await; self.rx.caught_up(&self.hub, 1).await; self.rx.take(); self.phone = Vt::new(cols, rows);
        self.t.inner.lock().await.screens.insert("t1".into(), Screen::new("", Vt::new(cols, rows), true, "running", 0, "")); self.t.fed("t1", 0, out).await; rest(&self.t).await; self.rx.caught_up(&self.hub, 1).await; self.rx.take();
        self.t.snap(1, "t1").await; self.step("opened").await;
    }
    async fn size(&mut self, cols: u32, rows: u32) { self.t.resize("t1", cols as _, rows as _).await; self.step(&format!("{cols}x{rows}")).await; tokio::time::sleep(CALM).await }
    async fn print(&mut self, what: &str, out: &[u8]) { self.t.fed("t1", 0, out).await; self.step(what).await }
    /// What came since the last step, and what a client shows then. Output that came in pieces is one piece: how it is cut is not the hub's to promise.
    async fn step(&mut self, what: &str) {
        use base64::Engine as _;
        rest(&self.t).await; self.rx.caught_up(&self.hub, 1).await; let mut frames: Vec<(Option<(usize, usize)>, Vec<u8>)> = vec![];
        for v in self.rx.take() { if v["t"] != "term" || v["thread"] != "t1" { continue } let b = frame::output(&v);
            match v["reset"].as_array() { Some(r) => frames.push((Some((r[0].as_u64().unwrap() as usize, r[1].as_u64().unwrap() as usize)), b)),
                None if b.is_empty() => {} None => match frames.last_mut() { Some((_, a)) => a.extend(b), None => frames.push((None, b)) } } }
        for (size, b) in &frames { if let Some((c, r)) = *size { self.vt = Vt::new(c, r); self.phone = Vt::keeping(&self.phone, c, r) } self.vt.feed(b); self.phone.feed(b) }
        let v = &self.vt; let whole = |ls: Vec<String>| ls.concat().replace(' ', "");
        // the hub's own screen, and its newest older lines
        let hub = self.t.inner.lock().await; let own = &hub.screens["t1"].vt; assert_eq!(sees(v), sees(own), "{what}");
        assert!(v.alt() || whole(reach(own)).ends_with(&whole(reach(v))), "{what}: the older lines are not the hub's");
        assert!(v.alt() || reach(&self.phone) == reach(v), "{what}: an iPhone has other lines");
        let look = |l: &vt::VLine| l.runs.iter().map(|r| json!([r.text, r.fg, r.bg, r.bold as u8 + 2 * r.underline as u8])).collect::<Vec<_>>();
        let older: Vec<vt::VLine> = (1..=v.history()).rev().map(|n| v.lines(n).remove(0)).collect(); let c = v.cursor();
        let mut want = json!({"alt": v.alt(), "size": [v.cols(), v.rows()], "screen": v.lines(0).iter().map(look).collect::<Vec<_>>(), "cursor": [c.x, c.y, c.visible as u8],
            "older": older.iter().map(|l| l.runs.iter().map(|r| r.text.as_str()).collect::<String>()).collect::<Vec<_>>()});
        if older.len() < 100 { want["olderLook"] = older.iter().map(look).collect::<Vec<_>>().into() }
        self.steps.push(json!({"after": what, "want": want, "frames": frames.iter().map(|(size, b)| { let mut f = json!({"b": base64::engine::general_purpose::STANDARD.encode(b)}); if let Some((c, r)) = size { f["reset"] = json!([c, r]) } f }).collect::<Vec<_>>()}));
    }
    fn end(&mut self, name: &str) { let s = std::mem::take(&mut self.steps); self.cases.push(json!({"name": name, "steps": s})) }
}
#[cfg(not(windows))]
#[tokio::test] async fn the_snapshots_every_client_is_tested_with_are_this_hubs() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/mobile/term_snapshot_cases.json");
    let (hub, _home, _work) = hub_in("golden").await; let t = get(&hub).unwrap();
    let mut g = Golden { rx: Tap::new(&hub, 1), t: t.clone(), hub, vt: Vt::new(80, 24), phone: Vt::new(80, 24), steps: vec![], cases: vec![] };
    let (out, lines) = sixty();
    g.start(47, 33, out.as_bytes()).await; assert_eq!(reach(&g.vt), lines);
    for (c, r) in [(36, 33), (47, 16), (47, 40)] { g.size(c, r).await; assert_eq!(reach(&g.vt), lines, "{c}x{r}") }
    g.print("more output", b"echo\r\necho\r\n$ ").await; g.end("sixty lines through a narrower, a lower and a higher size");

    let ask = "\x1b[2m+--------------------+\x1b[0m\r\n| > ask me           |\r\n\x1b[2m+--------------------+\x1b[0m\r\n\x1b[36m  tick 1\x1b[0m\x1b[2A\x1b[12G";
    g.start(47, 33, out.replace("$ ", ask).as_bytes()).await; let all = reach(&g.vt); assert_eq!(all.len(), 64);
    for (c, r) in [(36, 33), (47, 16), (47, 40)] { g.size(c, r).await; assert_eq!(reach(&g.vt), all, "{c}x{r}"); assert_eq!(g.vt.cursor().y + 3, r as usize) }
    g.end("an agent's box with rows below the cursor");

    let row = |i: usize| format!("\x1b[3{}mcolour {i}\x1b[0m \x1b[1;4;38;5;{}m\u{6f22}\u{5b57}\x1b[0m \x1b[7mturned\x1b[0m \x1b[48;2;9;{i};99mcaf\u{e9} \u{1f600}\x1b[0m \u{2502} the end of row {i}", i % 8, 20 + i);
    g.start(60, 12, ((1..=30).map(|i| row(i) + "\r\n").collect::<String>() + "$ ").as_bytes()).await;
    for (c, r) in [(31, 12), (60, 20)] { g.size(c, r).await } g.end("colours and wide characters");

    let plain: String = (1..=1900).map(|i| format!("line {i}\r\n")).collect(); g.start(80, 24, plain.as_bytes()).await;
    assert_eq!(g.vt.history(), emb::PAST_ROWS); g.end("the newest thousand rows");
    let loud: String = (1..=300).map(|i| (0..70).map(|c| format!("\x1b[38;2;{};{c};1mx", i % 250)).collect::<String>() + &format!("\x1b[0m{i}\r\n")).chain((1..=30).map(|i| format!("quiet {i}\r\n"))).collect();
    g.start(80, 24, loud.as_bytes()).await; assert!((60..250).contains(&g.vt.history()), "{}", g.vt.history()); g.end("the newest 128 KB");

    g.start(47, 33, out.as_bytes()).await; g.print("a full-screen program begins", b"\x1b[?1049h\x1b[H\x1b[2J\x1b[7mvim\x1b[0m").await;
    g.size(36, 16).await; assert_eq!(g.vt.history(), 0); g.t.snap(1, "t1").await; g.step("opened again").await; assert_eq!(g.vt.history(), 0);
    g.print("the program ends", b"\x1b[?1049l").await; assert_eq!(reach(&g.vt), lines); g.print("more output", b"echo\r\n$ ").await; g.end("a full-screen program begun and ended");

    // without the hidden string nobody ends: this hub ends it at the prompt, xterm.js does not
    let said = CUT.replace("\x1b^C\r\n$ \x1b^x", "\r\n$ "); assert_ne!(said, CUT); let at = |s: &str, n: usize| said.find(s).unwrap() + n;
    for (name, cut) in [("a colour", at("\x1b[38;2;95", 8)), ("a title", at("\x1b]2;another", 7)), ("a picture", at("\x1bPq#1", 4)), ("a hidden string", at("\x1b_Ga=T", 5)), ("a character of three bytes", at("\u{6f22}", 1)), ("a character of four bytes", at("\u{1f600}", 2)), ("an escape", at("\x1b[?2004h", 1))] {
        let all = [out.as_bytes(), b"\r\n", said.as_bytes()].concat(); let cut = cut + out.len() + 2;
        g.start(80, 12, &all[..cut]).await; g.print("the rest", &all[cut..]).await; g.end(&format!("in the middle of {name}"));
    }
    let _keep = &g.hub; let want = format!("[\n{}\n]\n", g.cases.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(",\n"));
    if std::env::var_os("BLESS").is_some() { std::fs::write(path, &want).unwrap() }
    assert!(std::fs::read_to_string(path).is_ok_and(|s| s == want), "the hub sends or shows something else than test/mobile/term_snapshot_cases.json says: BLESS=1 writes it again, then run the clients' tests");
}
