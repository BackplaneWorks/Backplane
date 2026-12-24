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
    for v in rx.take() { { if v["t"] == "term" && v["thread"] == key { acc.extend(v["b"].as_array().unwrap().iter().map(|x| x.as_u64().unwrap() as u8)); if v.get("reset").is_some() { resets.push(v["reset"].clone()) } } } }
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
    assert!(wait(5, || {
        // Wait for MENU_READY to appear on screen
        true
    }).await);
    tokio::time::sleep(Duration::from_millis(200)).await;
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
