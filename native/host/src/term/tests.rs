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
}
fn drain(rx: &Tap, key: &str, acc: &mut Vec<u8>, resets: &mut Vec<Value>) {
    for v in rx.take() { { if v["t"] == "term" && v["thread"] == key { acc.extend(frame::output(&v)); if v.get("reset").is_some() { resets.push(v["reset"].clone()) } } } }
}

// One deadline for all output and the exit notification, even if bytes keep arriving.
// A leaked slave can keep output open long after the reaper collected the child.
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
struct Seen { vt: Vt, held: u64, got: Vec<u8>, resets: usize, gap: bool, wrong: Vec<String> }
impl Seen {
    fn take(&mut self, v: &Value) {
        let (b, o) = (frame::output(v), v["o"].as_u64().unwrap());
        if let Some(r) = v["reset"].as_array() {
            if o < self.held { self.wrong.push(format!("a snapshot at {o} came after the output up to {}", self.held)) }
            self.vt = Vt::new(r[0].as_u64().unwrap() as usize, r[1].as_u64().unwrap() as usize); self.vt.feed(&b); self.held = o; self.resets += 1; self.gap = false;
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
    let mut c = Seen { vt: Vt::new(80, 24), held: 0, got: vec![], resets: 0, gap: false, wrong: vec![] };
    while let Ok(f) = ob.try_recv() { if let Out::Value(v) = f { if v["thread"] == "t1" { c.take(&v) } } }
    assert!(c.wrong.is_empty(), "{} of {} snapshots, {printed} bytes printed; the first: {}", c.wrong.len(), c.resets, c.wrong[0]); assert_eq!(c.held, printed); assert!(printed > 100 && c.resets > 3000);
}
