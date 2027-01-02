//! Keeping the bridges the person opened open: across a restart of this hub, and after a bridge ends by itself.
//!
//! Connect remembers the remote hub on this machine (`enterprise.vm.keep.<id>`; `enterprise.` settings never travel with a home move).
//! Disconnect, Stop, signing out, a revoked sign-in and a deleted remote hub forget it. Every bridge has one supervisor, which lives as
//! long as its entry in `State::bridges`: dropping or stopping the entry ends it.
//!
//! A reopen costs nothing and asks nothing. It never wakes, starts or creates a remote hub: it looks whether the hub runs, and runs
//! `cloud connect --no-wake`, because the relay would otherwise start a stopped hub on the first dial. It never begins a pairing
//! either: only the bridge the person's press opened may pair.
use super::*;

/// Waits before the next try; the last one repeats.
const WAITS: [u64; 7] = [5, 10, 20, 40, 80, 160, 300];
/// A sleeping hub is looked at no more often than this.
const ASLEEP: u64 = 60;
/// A bridge that held this long starts the waits over.
const STEADY: u64 = 60;
/// How often the server is asked whether the hub behind an open bridge still runs: the bridge program itself only keeps dialing.
const CHECK: u64 = 60;
/// How long a press that was refused keeps its reason on screen before a hub that is kept open is tried again.
const AFTER_REFUSAL: u64 = 60;

/// Seconds; a hundredth of them in the unit tests.
fn secs(n: u64) -> Duration { if cfg!(test) { Duration::from_millis(n * 10) } else { Duration::from_secs(n) } }

fn wait_secs(tries: usize, asleep: bool) -> u64 {
    let w = WAITS[tries.min(WAITS.len() - 1)];
    if asleep { w.max(ASLEEP) } else { w }
}

const KEEP: &str = "enterprise.vm.keep.";

pub(super) fn keep_key(vm_id: &str) -> String { format!("{KEEP}{vm_id}") }

pub(super) async fn kept(hub: &Arc<Hub>, vm_id: &str) -> bool {
    hub.setting(&keep_key(vm_id)).await.is_some_and(|v| !v.is_empty())
}

async fn all_kept(hub: &Arc<Hub>) -> Vec<String> {
    hub.settings_with_prefix(KEEP).await.into_iter().filter(|(_, v)| !v.is_empty()).filter_map(|(k, _)| k.strip_prefix(KEEP).map(str::to_string)).collect()
}

fn ours(sh: &Arc<Shared>, gen: u64, vm_id: &str) -> bool {
    sh.st.lock().unwrap().bridges.get(vm_id).is_some_and(|b| b.gen == gen)
}

/// Remember the person's press, unless it was taken back meanwhile (then false).
pub(super) async fn keep(hub: &Arc<Hub>, sh: &Arc<Shared>, gen: u64, vm_id: &str) -> bool {
    let _g = sh.keep.lock().await;
    if !ours(sh, gen, vm_id) { return false }
    if !kept(hub, vm_id).await { save_vm_setting(hub, &keep_key(vm_id), "1").await }
    true
}

async fn forget(hub: &Arc<Hub>, vm_id: &str) {
    if !copy::on() && kept(hub, vm_id).await { save_vm_setting(hub, &keep_key(vm_id), "").await }
}

/// Stop the bridge to `vm_id`, or every bridge, and do not open it again.
pub(super) async fn close(hub: &Arc<Hub>, sh: &Arc<Shared>, vm_id: Option<&str>) {
    let _g = sh.keep.lock().await;
    match vm_id {
        Some(id) => { stop_bridge_for(sh, id).await; forget(hub, id).await }
        None => { stop_all_bridges(sh).await; for id in all_kept(hub).await { forget(hub, &id).await } }
    }
}

/// A revoked sign-in closes every bridge for good; signing in again is a new start.
pub(super) async fn close_if_revoked(hub: &Arc<Hub>, sh: &Arc<Shared>) {
    if matches!(crate::enterprise::policy::state_for(&hub.cfg.home), crate::enterprise::policy::PolicyState::Revoked { .. }) { close(hub, sh, None).await }
}

/// Open every kept bridge that has no supervisor: at start, and when a refresh finds the account usable again.
pub(super) async fn reopen_kept(hub: &Arc<Hub>, sh: &Arc<Shared>, copy_hub: bool) {
    if copy_hub || !matches!(read_credentials(&hub.cfg.home), Ok(Some(_))) { return }
    {
        let _g = sh.keep.lock().await;
        for vm_id in all_kept(hub).await {
            if Uuid::parse_str(&vm_id).is_err() { continue }
            let (stop_tx, stop_rx) = oneshot::channel();
            let gen = {
                let mut g = sh.st.lock().unwrap();
                if g.bridges.contains_key(&vm_id) { continue }
                g.next_bridge_gen += 1;
                let gen = g.next_bridge_gen;
                let vm_name = g.vms.iter().find(|v| v.id == vm_id).map_or_else(|| "Remote VM".into(), |v| v.name.clone());
                g.bridges.insert(vm_id.clone(), BridgeProcess { gen, vm_id: vm_id.clone(), vm_name, peer_listen: String::new(), status: "connecting".into(), last_error: String::new(), stop_tx: Some(stop_tx) });
                gen
            };
            tokio::spawn(supervise(hub.clone(), sh.clone(), gen, vm_id, stop_rx, Start::Now));
        }
    }
    sh.publish(hub).await;
}

/// What a supervisor begins with.
pub(super) enum Start {
    /// the bridge the person's press just started
    Open(tokio::process::Child, String),
    /// look at the hub at once
    Now,
    /// the press was refused, and its reason stays readable for a while first
    Refused,
}

pub(super) async fn supervise(hub: Arc<Hub>, sh: Arc<Shared>, gen: u64, vm_id: String, mut stop: oneshot::Receiver<()>, start: Start) {
    tokio::select! {
        // (the bridge process dies with the dropped future: kill_on_drop)
        _ = &mut stop => {}
        _ = drive(&hub, &sh, gen, &vm_id, start) => {}
    }
    close_if_revoked(&hub, &sh).await;
    sh.publish(&hub).await;
}

async fn drive(hub: &Arc<Hub>, sh: &Arc<Shared>, gen: u64, vm_id: &str, start: Start) {
    // the bridge the person's press opened may pair; the ones that follow it by themselves never do
    let mut may_pair = matches!(start, Start::Open(..));
    let mut open = match start {
        Start::Open(child, listen) => Some((child, listen)),
        Start::Now => None,
        Start::Refused => { tokio::time::sleep(secs(AFTER_REFUSAL)).await; None }
    };
    let mut tries = 0;
    loop {
        let look = match open.take() {
            Some((child, listen)) => {
                let began = std::time::Instant::now();
                let (answered, end) = hold(hub, sh, gen, vm_id, child, listen, std::mem::take(&mut may_pair)).await;
                if answered && began.elapsed() >= secs(STEADY) { tries = 0 }
                end
            }
            None => look(hub, sh, gen, vm_id).await,
        };
        let (status, why) = match look {
            Look::Open(child, listen) => { open = Some((child, listen)); continue }
            Look::Asleep => ("asleep", String::new()),
            Look::Later(why) => ("reconnecting", why),
            Look::Gone => {
                let _g = sh.keep.lock().await;
                if ours(sh, gen, vm_id) { forget(hub, vm_id).await; stop_bridge_for(sh, vm_id).await }
                return
            }
        };
        mark(sh, gen, vm_id, "", status, &why);
        sh.publish(hub).await;
        tokio::time::sleep(secs(wait_secs(tries, status == "asleep"))).await;
        tries += 1;
    }
}

fn mark(sh: &Arc<Shared>, gen: u64, vm_id: &str, peer_listen: &str, status: &str, why: &str) {
    if let Some(b) = sh.st.lock().unwrap().bridges.get_mut(vm_id).filter(|b| b.gen == gen) {
        b.peer_listen = peer_listen.into();
        b.status = status.into();
        b.last_error = redact_enterprise_tokens(why);
    }
}

enum Look { Open(tokio::process::Child, String), Asleep, Later(String), Gone }

/// Whether the hub can be reached now, and its bridge if so. Only reads from the server.
async fn look(hub: &Arc<Hub>, sh: &Arc<Shared>, gen: u64, vm_id: &str) -> Look {
    let (url, token) = match read_credentials(&hub.cfg.home) {
        Ok(Some(c)) => c,
        Ok(None) => return Look::Gone,
        Err(e) => return Look::Later(e),
    };
    // (a revoked sign-in stops every bridge in there, this one too)
    if let Err(e) = refresh_account_with(&hub.cfg.home, &url, &token, sh).await { return Look::Later(e) }
    crate::enterprise::policy::publish_to_hub(hub).await;
    if let Err(denial) = crate::enterprise::policy::check_capability(&hub.cfg.home, crate::enterprise::policy::Capability::ComputeVmUse) { return Look::Later(denial.message) }
    {
        let mut g = sh.st.lock().unwrap();
        let name = g.vms.iter().find(|v| v.id == vm_id).map(|v| v.name.clone());
        if let (Some(b), Some(name)) = (g.bridges.get_mut(vm_id).filter(|b| b.gen == gen), name) { b.vm_name = name }
    }
    match hub_state(&url, &token, vm_id).await {
        Ok(HubState::Running) => {}
        Ok(HubState::Stopped) => return Look::Asleep,
        Ok(HubState::Deleted) => return Look::Gone,
        Ok(HubState::Changing) => return Look::Later(String::new()),
        Ok(HubState::Refused(e)) | Err(e) => return Look::Later(e),
    }
    match start_bridge(hub, sh, &url, vm_id, false).await {
        Ok((child, listen)) => Look::Open(child, listen),
        Err(e) => Look::Later(e),
    }
}

enum HubState { Running, Stopped, Changing, Deleted, /** the server does not take this sign-in */ Refused(String) }

/// What the server says of the hub. Only its own "terminated" means deleted: a hub that is missing from a list, or answers "not found",
/// may be one this person cannot see at the moment.
async fn hub_state(url: &str, token: &str, vm_id: &str) -> Result<HubState, String> {
    let (code, body) = api_call("GET", &format!("{url}/v1/vms/{vm_id}"), Some(token), None).await?;
    if code == 401 { return Ok(HubState::Refused(api_error_msg(code, &body))) }
    if code != 200 { return Err(format!("The server did not say whether this Cloud Hub runs ({})", api_error_msg(code, &body))) }
    let v: Value = serde_json::from_str(&body).map_err(|e| format!("parse /v1/vms/{vm_id}: {e}"))?;
    Ok(match v["state"].as_str().unwrap_or("") {
        "running" => HubState::Running,
        "terminated" => HubState::Deleted,
        "stopped" | "stopping" if v["kind"] != "desktop" => HubState::Stopped,
        _ => HubState::Changing,
    })
}

/// Runs until the bridge has ended, never answered, or leads to a hub that was stopped or deleted: whether it answered, and what is next.
#[allow(clippy::too_many_arguments)]
async fn hold(hub: &Arc<Hub>, sh: &Arc<Shared>, gen: u64, vm_id: &str, mut child: tokio::process::Child, listen: String, may_pair: bool) -> (bool, Look) {
    mark(sh, gen, vm_id, &format!("http://{listen}"), "connecting", "");
    sh.publish(hub).await;
    let Ok(Some((url, token))) = read_credentials(&hub.cfg.home) else { return (false, Look::Later("Sign in to Backplane Enterprise first".into())) };
    let pairing = auto_pair_bridge(hub.clone(), sh.clone(), gen, url, token, vm_id.to_string(), listen, may_pair);
    let changed = async {
        loop {
            tokio::time::sleep(secs(CHECK)).await;
            // the sign-in as it is now: `backplane cloud logout` takes it away beside a running hub
            let (url, token) = match read_credentials(&hub.cfg.home) {
                Ok(Some(c)) => c,
                Ok(None) => return Look::Gone,
                Err(_) => continue,
            };
            // (a server that does not answer says nothing about a bridge that works)
            match hub_state(&url, &token, vm_id).await {
                Ok(HubState::Stopped) => return Look::Asleep,
                Ok(HubState::Deleted) => return Look::Gone,
                // the refresh decides whether the sign-in is revoked, and then stops every bridge; not for one that was replaced meanwhile
                Ok(HubState::Refused(_)) if matches!(read_credentials(&hub.cfg.home), Ok(Some(now)) if now == (url.clone(), token.clone())) => {
                    let _ = refresh_account_with(&hub.cfg.home, &url, &token, sh).await;
                }
                _ => {}
            }
        }
    };
    tokio::pin!(pairing, changed);
    let mut answered = false;
    let end = loop {
        tokio::select! {
            res = child.wait() => break Look::Later(match res {
                Ok(st) if st.success() => "Cloud Hub disconnected".into(),
                Ok(st) => match st.code() { Some(code) => format!("Remote hub bridge exited (code {code})"), None => "Remote hub bridge stopped by signal".into() },
                Err(_) => "Remote hub bridge failed to wait for exit".into(),
            }),
            outcome = &mut pairing, if !answered => match outcome {
                BridgeOutcome::NoAnswer => break Look::Later("The Cloud Hub did not answer in time.".into()),
                BridgeOutcome::Paired | BridgeOutcome::Unpaired => answered = true,
            },
            end = &mut changed => break end,
        }
    };
    let _ = child.kill().await;
    (answered, end)
}

#[cfg(test)]
mod schedule {
    use super::*;

    #[test]
    fn the_waits_grow_and_never_end_up_fast() {
        let waits: Vec<u64> = (0..50).map(|n| wait_secs(n, false)).collect();
        assert_eq!(waits[..7], WAITS);
        assert!(waits.windows(2).all(|w| w[0] <= w[1]) && waits[6..].iter().all(|w| *w == 300));
        assert!((0..50).all(|n| wait_secs(n, true) >= ASLEEP), "a sleeping hub is not asked about every few seconds");
    }

    fn row_of(status: &str, error: &str) -> Value {
        let view = json!({"signedIn": true, "vms": [{"id": "vm-1", "name": "Hub", "state": "stopped", "tunnelState": "offline"}], "bridges": [{"vmId": "vm-1", "status": status, "lastError": error}]});
        rows(&json!({"enterprise": view.to_string()}), &|_| String::new()).into_iter().find(|r| r["vmId"] == "vm-1").unwrap()
    }

    #[test]
    fn a_sleeping_hub_and_a_lost_bridge_say_so_and_offer_connect_and_disconnect() {
        let actions = |r: &Value| r["buttons"].as_array().unwrap().iter().map(|b| b["action"].as_str().unwrap().to_string()).filter(|a| a != "enterprise-vm-secrets").collect::<Vec<_>>();
        for (status, error, says) in [("asleep", "", "connects again when it runs"), ("reconnecting", "it exited", "keeps trying · it exited")] {
            let r = row_of(status, error);
            assert!(r["note"].as_str().unwrap().contains(says), "{r}");
            assert_eq!(actions(&r), ["enterprise-vm-connect", "enterprise-vm-disconnect"], "{r}");
            assert_ne!(r["tone"], "bad", "{r}");
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::tests::{rand_uuid, test_hub, STUCK};
    use super::*;
    use tokio::io::AsyncReadExt;

    /// An Enterprise server that writes down what it is asked.
    #[derive(Default)]
    struct Cloud { asked: Vec<String>, vms: Vec<(String, String)>, revoked: bool, garbled: bool, slow_logout: bool }

    async fn cloud(vms: &[(&str, &str)]) -> (Arc<Mutex<Cloud>>, String) {
        let c = Arc::new(Mutex::new(Cloud { vms: vms.iter().map(|(i, s)| (i.to_string(), s.to_string())).collect(), ..Default::default() }));
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let c2 = c.clone();
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                let c = c2.clone();
                tokio::spawn(async move { reply(s, |line| c.lock().unwrap().answer(line), || c.lock().unwrap().slow_logout).await });
            }
        });
        (c, url)
    }

    impl Cloud {
        fn answer(&mut self, line: &str) -> (u16, Value) {
            self.asked.push(line.to_string());
            match line {
                _ if self.revoked => (401, json!({"error": {"message": "signed out elsewhere"}})),
                "GET /v1/me" => (200, json!({"email": "person@example.com", "tenantName": "T", "role": "member"})),
                l if self.garbled && l.starts_with("GET /v1/vms") => (200, json!({"oops": true})),
                l if l.starts_with("GET /v1/vms/") => match self.vms.iter().find(|(id, _)| l.ends_with(id.as_str())) {
                    Some((id, state)) => (200, json!({"id": id, "name": "Hub", "state": state, "kind": "cloud"})),
                    None => (404, json!({"error": {"code": "not_found", "message": "not found"}})),
                },
                // (as the server does: a deleted hub is not in the list, and its own page says so)
                "GET /v1/vms" => (200, Value::Array(self.vms.iter().filter(|(_, state)| state != "terminated").map(|(id, state)| json!({"id": id, "name": "Hub", "state": state, "tunnelState": "offline"})).collect())),
                l if l.starts_with("POST ") && (l.ends_with("/wake") || l.ends_with("/stop") || l.ends_with("/logout")) => (200, json!({})),
                _ => (404, json!({})),
            }
        }
        fn count(&self, what: &str) -> usize { self.asked.iter().filter(|l| l.contains(what)).count() }
    }

    async fn reply(mut s: tokio::net::TcpStream, f: impl FnOnce(&str) -> (u16, Value), slow: impl FnOnce() -> bool) {
        let mut buf = vec![0u8; 16384];
        let Ok(n) = s.read(&mut buf).await else { return };
        let text = String::from_utf8_lossy(&buf[..n]);
        let mut w = text.split_whitespace();
        let (code, body) = f(&format!("{} {}", w.next().unwrap_or(""), w.next().unwrap_or("").split('?').next().unwrap_or("")));
        let body = body.to_string();
        if text.starts_with("POST /v1/auth/logout") && slow() { tokio::time::sleep(Duration::from_millis(800)).await }
        let _ = s.write_all(format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
    }

    /// A hub signed in to `url`, and a stand-in for `backplane cloud connect` that writes down its arguments and then runs `then`.
    struct Desk { th: crate::hub::TestHub, sh: Arc<Shared>, log: PathBuf, bin: String }

    impl Desk {
        async fn new(label: &str, url: &str, then: &str) -> Desk {
            let th = test_hub(label).await;
            write_credentials(&th.cfg.home, url, "bpe_u_reopen_test").unwrap();
            let (log, bin) = (th.cfg.home.join("starts.txt"), th.cfg.home.join("stand-in.sh"));
            crate::plat::tmp::exe(&bin, format!("#!/bin/sh\necho \"$@\" >> '{}'\n{then}\n", log.display()));
            let bin = bin.to_string_lossy().into_owned();
            let sh = fresh(&bin);
            Desk { th, sh, log, bin }
        }
        async fn press(&self, action: &str, vm: &str) { act(&self.th, &self.sh, action, vm, &json!({})).await.unwrap(); }
        /// A restart: everything in memory goes, the bridges with it; then the hub starts on the same home.
        fn restart(&mut self) { self.down(); self.up() }
        fn down(&mut self) { *self.sh.st.lock().unwrap() = State::default(); self.sh = fresh(&self.bin); }
        fn up(&self) { begin(&self.th.hub, &self.sh) }
        /// The stand-in's starts for `vm`.
        fn starts(&self, vm: &str) -> Vec<String> { std::fs::read_to_string(&self.log).unwrap_or_default().lines().filter(|l| l.contains(vm)).map(str::to_string).collect() }
        fn status(&self, vm: &str) -> String { self.sh.st.lock().unwrap().bridges.get(vm).map_or(String::new(), |b| b.status.clone()) }
        /// The remote hub answers at the local address of `vm`'s latest bridge.
        async fn answer(&self, vm: &str) -> tokio::task::JoinHandle<()> {
            let line = self.starts(vm).pop().unwrap();
            let at = line.split("--peer-listen ").nth(1).unwrap().split_whitespace().next().unwrap().to_string();
            let l = TcpListener::bind(&at).await.unwrap();
            tokio::spawn(async move { while let Ok((s, _)) = l.accept().await { reply(s, |_| (200, json!({})), || false).await } })
        }
    }

    fn fresh(bin: &str) -> Arc<Shared> {
        let sh = Arc::new(Shared::default());
        sh.st.lock().unwrap().test_cli = Some(CloudCli { bin: bin.into(), legacy: false });
        sh
    }

    async fn until(what: &str, f: impl Fn() -> bool) {
        let t = std::time::Instant::now();
        while !f() { assert!(t.elapsed() < STUCK, "still waiting: {what}"); tokio::time::sleep(Duration::from_millis(10)).await }
    }
    /// Long enough for a start and several tries at test speed.
    async fn a_while() { tokio::time::sleep(Duration::from_millis(1500)).await }

    const STAY: &str = "exec sleep 300";

    #[tokio::test]
    async fn two_connected_hubs_come_back_after_a_restart_and_nothing_is_woken() {
        let (a, b, never) = (rand_uuid(), rand_uuid(), rand_uuid());
        let (c, url) = cloud(&[(&a, "running"), (&b, "running"), (&never, "running")]).await;
        let mut d = Desk::new("reopen-two", &url, STAY).await;
        d.press("enterprise-vm-connect", &a).await;
        d.press("enterprise-vm-connect", &b).await;
        until("both bridges", || d.starts(&a).len() == 1 && d.starts(&b).len() == 1).await;
        assert!(!d.starts(&a)[0].contains("--no-wake"), "the person's press may wake it");
        assert_eq!(c.lock().unwrap().count("/wake"), 2);

        d.restart();
        until("both bridges again", || d.starts(&a).len() == 2 && d.starts(&b).len() == 2).await;
        assert!([&a, &b].iter().all(|v| d.starts(v)[1].contains("--no-wake")), "the relay may not wake it either");
        a_while().await;
        assert_eq!((d.starts(&a).len(), d.starts(&b).len()), (2, 2), "one bridge each");
        assert!(d.starts(&never).is_empty(), "a hub nobody connected is left alone");
        assert_eq!(c.lock().unwrap().count("/wake"), 2, "no wake on a reopen");
    }

    #[tokio::test]
    async fn a_stopped_hub_shows_asleep_is_not_woken_and_opens_once_it_runs() {
        let (up, down) = (rand_uuid(), rand_uuid());
        let (c, url) = cloud(&[(&up, "running"), (&down, "running")]).await;
        let mut d = Desk::new("reopen-asleep", &url, STAY).await;
        d.press("enterprise-vm-connect", &up).await;
        d.press("enterprise-vm-connect", &down).await;
        until("both bridges", || d.starts(&up).len() == 1 && d.starts(&down).len() == 1).await;
        d.down();
        c.lock().unwrap().vms[1].1 = "stopped".into();
        d.up();
        until("asleep", || d.status(&down) == "asleep").await;
        until("the other one is not held up", || d.starts(&up).len() == 2).await;
        a_while().await;
        assert_eq!((d.status(&down).as_str(), d.starts(&down).len()), ("asleep", 1));
        assert_eq!(d.sh.view()["cloudProgress"]["phase"] == "failed", false);
        assert_eq!(c.lock().unwrap().count("/wake"), 2, "only the two presses woke anything");

        c.lock().unwrap().vms[1].1 = "running".into(); // woken from elsewhere
        until("it opens", || d.starts(&down).len() == 2).await;
        assert_eq!(c.lock().unwrap().count("/wake"), 2);
    }

    #[tokio::test]
    async fn a_bridge_that_keeps_ending_is_tried_again_ever_more_slowly() {
        let vm = rand_uuid();
        let (c, url) = cloud(&[(&vm, "running")]).await;
        let d = Desk::new("reopen-exit", &url, "exit 3").await;
        d.press("enterprise-vm-connect", &vm).await;
        until("it is tried again", || d.starts(&vm).len() >= 3).await;
        until("the row says why", || d.sh.view()["bridges"][0]["status"] == "reconnecting").await;
        assert_eq!(d.sh.view()["bridges"][0]["lastError"], "Remote hub bridge exited (code 3)");
        tokio::time::sleep(Duration::from_millis(2000)).await;
        // the waits at test speed: 50, 100, 200, 400, 800, 1600 ms
        assert!(d.starts(&vm).len() <= 8, "{} starts", d.starts(&vm).len());
        assert_eq!(c.lock().unwrap().count("/wake"), 1);
        // the person's Disconnect ends it while it waits
        d.press("enterprise-vm-disconnect", &vm).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let n = d.starts(&vm).len();
        tokio::time::sleep(Duration::from_millis(3500)).await;
        assert_eq!((d.starts(&vm).len(), d.status(&vm)), (n, String::new()));
    }

    #[tokio::test]
    async fn a_bridge_nothing_answers_through_is_replaced() {
        let vm = rand_uuid();
        let (c, url) = cloud(&[(&vm, "running")]).await;
        let d = Desk::new("reopen-mute", &url, STAY).await;
        d.sh.st.lock().unwrap().test_hello_tries = Some(1);
        d.press("enterprise-vm-connect", &vm).await;
        until("a second bridge", || d.starts(&vm).len() >= 2).await;
        assert!(d.starts(&vm)[1].contains("--no-wake"));
        assert_eq!(c.lock().unwrap().count("/wake"), 1);
    }

    #[tokio::test]
    async fn each_way_of_leaving_a_hub_forgets_it() {
        for how in ["disconnect", "disconnect all", "stop", "sign out", "account sign-out", "revoked", "deleted", "deleted while connected", "revoked while connected", "signed out beside it", "signed out while off"] {
            let (vm, other) = (rand_uuid(), rand_uuid());
            let (c, url) = cloud(&[(&vm, "running"), (&other, "running")]).await;
            let mut d = Desk::new("reopen-forget", &url, STAY).await;
            d.press("enterprise-vm-connect", &vm).await;
            d.press("enterprise-vm-connect", &other).await;
            until("both bridges", || d.starts(&vm).len() == 1 && d.starts(&other).len() == 1).await;
            assert!(kept(&d.th, &vm).await && kept(&d.th, &other).await, "{how}");
            let mut other_stays = false;
            match how {
                "disconnect" => { d.press("enterprise-vm-disconnect", &vm).await; other_stays = true }
                "disconnect all" => d.press("enterprise-vm-disconnect", "").await,
                "stop" => { d.press("enterprise-vm-stop", &vm).await; other_stays = true }
                "sign out" => d.press("enterprise-logout", "").await,
                "account sign-out" => { sync_before_signout_with(&d.th, &d.sh).await; clear_credentials(&d.th.cfg.home).unwrap() }
                "revoked while connected" => c.lock().unwrap().revoked = true,
                "signed out beside it" => clear_credentials(&d.th.cfg.home).unwrap(), // `backplane cloud logout`
                "revoked" => { c.lock().unwrap().revoked = true; d.restart() }
                "deleted" => { c.lock().unwrap().vms[0].1 = "terminated".into(); d.restart(); other_stays = true }
                "deleted while connected" => { c.lock().unwrap().vms[0].1 = "terminated".into(); other_stays = true }
                _ => { d.down(); clear_credentials(&d.th.cfg.home).unwrap(); d.up() }
            }
            let t = std::time::Instant::now();
            while kept(&d.th, &vm).await || kept(&d.th, &other).await != other_stays { assert!(t.elapsed() < STUCK, "{how}: not forgotten"); tokio::time::sleep(Duration::from_millis(10)).await }

            // signed in again and started again: what was forgotten stays closed
            { let mut c = c.lock().unwrap(); c.revoked = false; if how.starts_with("deleted") { c.vms[0].1 = "running".into() } }
            write_credentials(&d.th.cfg.home, &url, "bpe_u_reopen_test").unwrap();
            crate::enterprise::policy::clear(&d.th.cfg.home);
            let before = d.starts(&vm).len();
            d.restart();
            a_while().await;
            assert_eq!((d.starts(&vm).len(), d.status(&vm)), (before, String::new()), "{how}");
            assert_eq!(!d.status(&other).is_empty(), other_stays, "{how}");
        }
    }

    #[tokio::test]
    async fn a_server_that_cannot_be_reached_forgets_nothing() {
        let vm = rand_uuid();
        let (_c, url) = cloud(&[(&vm, "running")]).await;
        let mut d = Desk::new("reopen-offline", &url, STAY).await;
        d.press("enterprise-vm-connect", &vm).await;
        until("the bridge", || d.starts(&vm).len() == 1).await;
        d.down();
        write_credentials(&d.th.cfg.home, "http://127.0.0.1:1", "bpe_u_reopen_test").unwrap();
        d.up();
        until("it says so", || d.status(&vm) == "reconnecting").await;
        assert!(kept(&d.th, &vm).await);
        write_credentials(&d.th.cfg.home, &url, "bpe_u_reopen_test").unwrap(); // the network is back
        until("it opens", || d.starts(&vm).len() == 2).await;
    }

    #[tokio::test]
    async fn a_copy_hub_opens_nothing() {
        let vm = rand_uuid();
        let (c, url) = cloud(&[(&vm, "running")]).await;
        let d = Desk::new("reopen-copy", &url, STAY).await;
        save_vm_setting(&d.th, &keep_key(&vm), "1").await; // the log it was copied from had a bridge
        reopen_kept(&d.th, &d.sh, true).await;
        a_while().await;
        assert!(d.starts(&vm).is_empty() && d.status(&vm).is_empty() && c.lock().unwrap().asked.is_empty());
    }

    #[tokio::test]
    async fn a_reopened_bridge_uses_the_pairing_there_is_and_never_begins_one() {
        let (vm, gone) = (rand_uuid(), rand_uuid());
        let (c, url) = cloud(&[(&vm, "running"), (&gone, "running")]).await;
        let mut d = Desk::new("reopen-pair", &url, STAY).await;
        std::fs::write(d.th.cfg.home.join("token"), "root-token").unwrap();
        let (reg, routes) = crate::net::start::open(&d.th.cfg.home, "127.0.0.1", 1).unwrap();
        let table = crate::net::peers::PeerTable::new();
        let peering = Arc::new(crate::net::peering::Peering::new(d.th.cfg.home.clone(), reg, table.clone(), routes, false, "127.0.0.1", 1));
        for (v, peer) in [(&vm, "p-linked"), (&gone, "p-unlinked")] {
            let port = allocate_peer_listen_for_vm(&d.th, v).await.unwrap();
            save_vm_setting(&d.th, &vm_peer_key(v), peer).await;
            save_vm_setting(&d.th, &keep_key(v), "1").await;
            d.th.commit(&json!({"$": "PeerSet", "id": peer, "name": "Hub", "url": format!("http://{port}"), "revoked": peer == "p-unlinked", "at": 1})).await.unwrap();
        }
        d.restart();
        d.sh.st.lock().unwrap().test_peering = Some(peering);
        until("both bridges", || d.starts(&vm).len() == 1 && d.starts(&gone).len() == 1).await;
        let _answers = (d.answer(&vm).await, d.answer(&gone).await);
        tokio::time::sleep(Duration::from_millis(600)).await;
        table.start(&d.th.hub).await; // the table of linked machines comes late, as at a start
        until("linked as before", || d.status(&vm) == "paired").await;
        until("the unlinked one is not paired again", || d.status(&gone) == "connected").await;
        assert!(d.sh.view().to_string().contains("no longer paired"));
        assert_eq!(c.lock().unwrap().count("/pairing"), 0, "no pairing was asked for");
        assert_eq!(c.lock().unwrap().count("/wake"), 0);
    }

    #[tokio::test]
    async fn an_open_bridge_to_a_hub_that_was_stopped_shows_it_asleep() {
        let vm = rand_uuid();
        let (c, url) = cloud(&[(&vm, "running")]).await;
        let d = Desk::new("reopen-stopped", &url, STAY).await;
        d.press("enterprise-vm-connect", &vm).await;
        until("the bridge", || d.starts(&vm).len() == 1).await;
        c.lock().unwrap().vms[0].1 = "stopped".into(); // it idled out, or was stopped in the portal
        until("asleep", || d.status(&vm) == "asleep").await;
        assert!(kept(&d.th, &vm).await);
        c.lock().unwrap().vms[0].1 = "running".into();
        until("it opens", || d.starts(&vm).len() == 2).await;
        assert_eq!(c.lock().unwrap().count("/wake"), 1);
    }

    #[tokio::test]
    async fn a_hub_the_server_does_not_list_is_not_taken_for_deleted() {
        let vm = rand_uuid();
        let (c, url) = cloud(&[(&vm, "running")]).await;
        let mut d = Desk::new("reopen-unlisted", &url, STAY).await;
        d.press("enterprise-vm-connect", &vm).await;
        until("the bridge", || d.starts(&vm).len() == 1).await;
        for garbled in [true, false] {
            d.down();
            { let mut c = c.lock().unwrap(); c.garbled = garbled; if !garbled { c.vms.clear() } }
            d.up();
            until("it is tried later", || d.status(&vm) == "reconnecting").await;
            a_while().await;
            assert!(kept(&d.th, &vm).await && d.starts(&vm).len() == 1, "garbled: {garbled}");
        }
        c.lock().unwrap().vms.push((vm.clone(), "running".into()));
        until("it opens", || d.starts(&vm).len() == 2).await;
    }

    #[tokio::test]
    async fn a_connect_pressed_during_a_sign_out_does_not_outlive_it() {
        let vm = rand_uuid();
        let (c, url) = cloud(&[(&vm, "running")]).await;
        c.lock().unwrap().slow_logout = true;
        let d = Desk::new("reopen-signout", &url, STAY).await;
        let none = json!({});
        let out = act(&d.th, &d.sh, "enterprise-logout", "", &none);
        let press = async {
            until("the sign-out asks the server", || c.lock().unwrap().count("/logout") == 1).await;
            let _ = act(&d.th, &d.sh, "enterprise-vm-connect", &vm, &none).await;
        };
        let (out, ()) = tokio::join!(out, press);
        out.unwrap();
        a_while().await;
        assert!(!kept(&d.th, &vm).await && d.status(&vm).is_empty());
    }

    #[tokio::test]
    async fn only_the_bridge_of_the_press_may_pair() {
        let vm = rand_uuid();
        let (c, url) = cloud(&[(&vm, "running")]).await;
        let d = Desk::new("reopen-pair-once", &url, "sleep 4; exit 3").await;
        let (reg, routes) = { std::fs::write(d.th.cfg.home.join("token"), "root-token").unwrap(); crate::net::start::open(&d.th.cfg.home, "127.0.0.1", 1).unwrap() };
        d.sh.st.lock().unwrap().test_peering = Some(Arc::new(crate::net::peering::Peering::new(d.th.cfg.home.clone(), reg, crate::net::peers::PeerTable::new(), routes, false, "127.0.0.1", 1)));
        d.press("enterprise-vm-connect", &vm).await;
        until("the bridge", || d.starts(&vm).len() == 1).await;
        let first = d.answer(&vm).await;
        until("the press asks to pair", || c.lock().unwrap().count("/pairing") > 0).await;
        first.abort(); // (it holds the port the next bridge gets)
        until("the next bridge", || d.starts(&vm).len() == 2).await;
        let asked = c.lock().unwrap().count("/pairing");
        let _second = d.answer(&vm).await;
        until("it says what is missing", || d.sh.view().to_string().contains("not paired with it yet")).await;
        assert_eq!(c.lock().unwrap().count("/pairing"), asked);
    }

    #[tokio::test]
    async fn a_relay_client_without_the_no_wake_switch_is_never_run_by_itself() {
        let vm = rand_uuid();
        let (_c, url) = cloud(&[(&vm, "running")]).await;
        let mut d = Desk::new("reopen-legacy", &url, STAY).await;
        d.press("enterprise-vm-connect", &vm).await;
        until("the bridge", || d.starts(&vm).len() == 1).await;
        d.down();
        d.sh.st.lock().unwrap().test_cli = Some(CloudCli::legacy(d.bin.clone()));
        d.up();
        until("the row says why", || d.sh.view().to_string().contains("Press Connect to open")).await;
        assert_eq!(d.starts(&vm).len(), 1);
    }

    #[tokio::test]
    async fn a_sign_in_that_cannot_be_read_or_was_replaced_closes_nothing() {
        let vm = rand_uuid();
        let (c, url) = cloud(&[(&vm, "running")]).await;
        let d = Desk::new("reopen-replaced", &url, STAY).await;
        d.press("enterprise-vm-connect", &vm).await;
        until("the bridge", || d.starts(&vm).len() == 1).await;
        let _answers = d.answer(&vm).await;
        let asked = || c.lock().unwrap().count(&format!("GET /v1/vms/{vm}"));
        until("the bridge is watched", || asked() > 0).await;
        std::fs::write(secret_path(&d.th.cfg.home), "{ half a fi").unwrap();
        a_while().await;
        write_credentials(&d.th.cfg.home, &url, "bpe_u_another_token").unwrap();
        let before = asked();
        until("it asks again", || asked() > before).await;
        assert!(kept(&d.th, &vm).await);
        assert_eq!((d.starts(&vm).len(), d.status(&vm).is_empty()), (1, false));
    }
}
