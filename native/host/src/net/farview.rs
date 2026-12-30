//! The viewers of a project on another of the owner's machines: the drawing is made where the files are.
//!
//! Owning side: a request of `Router` (`viewer.call`) runs the viewers' own methods (`kicad.watch`, `kicad.info`, ...) for a client of its own that
//! stands for one window on the other machine (`sub`); what those methods push to a client (plot frames, notes, sheets) is held in that client's outbox
//! until `viewer.pull` takes it. The pulling side forwards each frame to its real client as it came, so the picture is the owner's, not drawn here.
use crate::hub::{Conn, Hub, Out, Outbox};
#[cfg(test)]
use std::path::Path;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// The methods a window of another machine may run here for what it watches: only the viewers' reads.
/// The thread's terminal is one too: a shell there, in the thread's folder, its output forwarded like the drawings' frames (`pull_loop`).
pub const METHODS: &[&str] = &["kicad.watch", "kicad.watch.set", "kicad.resync", "kicad.box_select", "kicad.mech_select", "kicad.info", "kicad.warm", "kicad.probe", "history.steps", "term.open", "term.input", "term.resize", "machine.term.new", "machine.term.signin", "machine.term.read", "machine.term.write", "machine.term.resize", "machine.term.stop"];
pub fn is_viewer(m: &str) -> bool { METHODS.contains(&m) }
/// The most a window may hold open here at once (a thread of its own per window), and how long one may sit unread when not actively pushed.
const MAX_SUBS: usize = 64;
const IDLE_MS: u64 = 120_000;
/// The most one pull carries (a whole model may be larger: it goes alone).
const PULL_BYTES: usize = 6 << 20;
const PULL_WAIT: Duration = Duration::from_millis(900);

type SubKey = (PathBuf, String, u64); // (home, link, sub)
struct Sub {
    client: u64,
    out: Arc<tokio::sync::Mutex<Outbox>>,
    seen_ms: Arc<AtomicU64>,
    pushing: Arc<AtomicBool>,
}
fn subs() -> &'static Mutex<HashMap<SubKey, Sub>> {
    static S: OnceLock<Mutex<HashMap<SubKey, Sub>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

struct PushGuard(Arc<AtomicBool>);
impl Drop for PushGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Ensure a `/far/ws` binary push task is running for `(home, link, sub)` whenever the socket is connected.
fn ensure_push_task(
    home: PathBuf,
    link: String,
    sub: u64,
    out: Arc<tokio::sync::Mutex<Outbox>>,
    seen_ms: Arc<AtomicU64>,
    pushing: Arc<AtomicBool>,
) {
    if !super::peerws::open(&home, &link) {
        return;
    }
    if pushing
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    tokio::spawn(async move {
        let _guard = PushGuard(pushing);
        let mut g = out.lock().await;
        while let Some(o) = g.recv().await {
            seen_ms.store(now_ms(), Ordering::Relaxed);
            let sent = match o {
                Out::Raw(b) => super::peerws::push_viewer_raw(&home, &link, sub, &b),
                Out::Value(v) => super::peerws::push_viewer_json(&home, &link, sub, &v),
                Out::Close => break,
            };
            if !sent {
                break;
            }
        }
    });
}

/// Revive `/far/ws` push tasks for any existing viewer subscriptions from `link` after a reconnect.
pub fn on_peer_connected(hub: &Arc<Hub>, link: &str) {
    let home = hub.cfg.home.clone();
    let live: Vec<(u64, Arc<tokio::sync::Mutex<Outbox>>, Arc<AtomicU64>, Arc<AtomicBool>)> = {
        let m = subs().lock().unwrap();
        let now = now_ms();
        m.iter()
            .filter(|(k, _)| k.0 == home && k.1 == link)
            .map(|(k, s)| {
                s.seen_ms.store(now, Ordering::Relaxed);
                (k.2, s.out.clone(), s.seen_ms.clone(), s.pushing.clone())
            })
            .collect()
    };
    for (sub, out, seen_ms, pushing) in live {
        ensure_push_task(home.clone(), link.to_string(), sub, out, seen_ms, pushing);
    }
}

/// Number of active remote viewer subscriptions currently held on `home` for `link`.
#[cfg(test)]
pub fn active_count(home: &Path, link: &str) -> usize {
    subs()
        .lock()
        .unwrap()
        .keys()
        .filter(|k| k.0 == home && k.1 == link)
        .count()
}

fn sub_of(
    hub: &Arc<Hub>,
    link: &str,
    sub: u64,
    create: bool,
) -> Option<(u64, Arc<tokio::sync::Mutex<Outbox>>, Arc<AtomicBool>)> {
    let home = hub.cfg.home.clone();
    let now = now_ms();
    let mut m = subs().lock().unwrap();
    // Sweep only this hub's stale entries that are not actively pushed over a live `/far/ws` socket.
    let old: Vec<SubKey> = m
        .iter()
        .filter(|(k, s)| {
            k.0 == home
                && now.saturating_sub(s.seen_ms.load(Ordering::Relaxed)) > IDLE_MS
                && (!s.pushing.load(Ordering::Acquire) || !super::peerws::open(&home, &k.1))
        })
        .map(|(k, _)| k.clone())
        .collect();
    for k in old {
        if let Some(s) = m.remove(&k) {
            hub.detach(s.client);
            if let Some(t) = crate::term::get(hub) { tokio::spawn(async move { t.lose_machine_shells(s.client, &k.1).await; }); }
        }
    }
    let key = (home.clone(), link.to_string(), sub);
    if let Some(s) = m.get(&key) {
        s.seen_ms.store(now, Ordering::Relaxed);
        let (client, out, seen_ms, pushing) = (s.client, s.out.clone(), s.seen_ms.clone(), s.pushing.clone());
        drop(m);
        ensure_push_task(home, link.to_string(), sub, out.clone(), seen_ms, pushing.clone());
        return Some((client, out, pushing));
    }
    let home_count = m.keys().filter(|k| k.0 == home).count();
    if !create || home_count >= MAX_SUBS {
        return None;
    }
    let client = hub.fresh_client();
    let out = Arc::new(tokio::sync::Mutex::new(hub.attach(client)));
    let seen_ms = Arc::new(AtomicU64::new(now));
    let pushing = Arc::new(AtomicBool::new(false));
    m.insert(
        key,
        Sub {
            client,
            out: out.clone(),
            seen_ms: seen_ms.clone(),
            pushing: pushing.clone(),
        },
    );
    drop(m);
    ensure_push_task(home, link.to_string(), sub, out.clone(), seen_ms, pushing.clone());
    Some((client, out, pushing))
}

/// `viewer.call {sub, m, p}`: the viewer method `m` for the window `sub` of `link`; the reply frame is the answer. With `run` and `no` it is done
/// once, in its turn (net/fartype.rs), and typed bytes are base64.
pub async fn call(hub: &Arc<Hub>, link: &str, p: &Value) -> Value {
    let (Some(run), Some(no)) = (p["run"].as_str().map(String::from), p["no"].as_u64()) else { return act(hub, link, p).await };
    let (hub, link, mut p) = (hub.clone(), link.to_string(), p.clone());
    if p["m"] == "term.input" { p["p"]["b"] = json!(super::fartype::typed("machine.term.write", &p["p"])) }
    // (on a task: a connection that ends in the middle must not leave it done and not counted)
    tokio::spawn(async move { super::fartype::once(&link, &run, no, act(&hub, &link, &p)).await }).await.unwrap_or_else(|_| json!({"t":"reply","ok":false,"error":"no answer"}))
}
async fn act(hub: &Arc<Hub>, link: &str, p: &Value) -> Value {
    let (sub, m) = (p["sub"].as_u64().unwrap_or(0), p["m"].as_str().unwrap_or(""));
    if !is_viewer(m) { return json!({"t":"reply","ok":false,"error":"not something this machine shows"}) }
    // a terminal only of a thread of this machine (a shell in its folder), never one named by another machine's id
    if m.starts_with("term.") {
        let th = p["p"]["thread"].as_str().unwrap_or("");
        let known = !th.is_empty() && !super::far::is(th) && hub.model().await.threads.get(th).map_or(false, |t| !t.deleted);
        if !known { return json!({"t":"reply","ok":false,"error":"no such thread here"}) }
    }
    let Some((client, _, _)) = sub_of(hub, link, sub, true) else { return json!({"t":"reply","ok":false,"error":"too many windows of other machines are open here"}) };
    if m.starts_with("machine.term.") {
        if let Err(e) = crate::enterprise::policy::check_rpc(&hub.cfg.home, m, &p["p"]) {
            return json!({"t":"reply","ok":false,"error":e.message,"errorCode":e.code})
        }
        // (also to stop it: that a window is gone may be told before what it closed last)
        if let (Some(t), "machine.term.read" | "machine.term.stop") = (crate::term::get(hub), m) { t.take_over(client, link, p["p"]["thread"].as_str().unwrap_or("")).await }
        let result = crate::data::term::machine_owner(hub, client, m, &p["p"]).await;
        return match result {
            Ok(result) => json!({"t":"reply","ok":true,"result":result}),
            Err(error) => json!({"t":"reply","ok":false,"error":error}),
        }
    }
    let mut c = Conn { local_view_socket: false, sent: vec![], client, gen: "far".into(), view_id: String::new(), target: Value::Null, cbor: false, lastrev: 0 };
    let out = hub.request_here(&mut c, &json!({"id": 0, "m": m, "p": p.get("p").cloned().unwrap_or(Value::Null)})).await;
    out.into_iter().find(|v| v["t"] == "reply").unwrap_or_else(|| json!({"t":"reply","ok":false,"error":"no answer"}))
}
/// `viewer.pull {sub}`: what was pushed to that window since the last pull, waiting a moment for the first: `{"frames":[{"j": json} | {"r": base64}], "gone": bool}`.
pub async fn pull(hub: &Arc<Hub>, link: &str, p: &Value) -> Value {
    use base64::Engine;
    let Some((_, out, pushing)) = sub_of(hub, link, p["sub"].as_u64().unwrap_or(0), false) else { return json!({"frames":[], "gone": true}) };
    if pushing.load(Ordering::Acquire) {
        return json!({"frames": [], "gone": false});
    }
    let mut out = out.lock().await;
    let (mut frames, mut bytes) = (vec![], 0usize);
    let take = |o: Out, frames: &mut Vec<Value>, bytes: &mut usize| match o {
        Out::Value(v) => { *bytes += v.to_string().len(); frames.push(json!({"j": v})) }
        Out::Raw(b) => { *bytes += b.len(); frames.push(json!({"r": base64::engine::general_purpose::STANDARD.encode(b)})) }
        Out::Close => {}
    };
    match tokio::time::timeout(PULL_WAIT, out.recv()).await { Ok(Some(o)) => take(o, &mut frames, &mut bytes), Ok(None) => return json!({"frames":[], "gone": true}), Err(_) => return json!({"frames":[], "gone": false}) }
    while bytes < PULL_BYTES { match out.try_recv() { Ok(o) => take(o, &mut frames, &mut bytes), Err(_) => break } }
    json!({"frames": frames, "gone": false})
}
/// A new socket from `link` took the place of one that was still open. The windows' watches and terminals here go on; what was written into the old
/// one last may never have arrived, so each terminal that printed lately is shown again. (Boards are asked for anew by the other end.)
pub async fn moved(hub: &Arc<Hub>, link: &str) {
    let clients: Vec<u64> = subs().lock().unwrap().iter().filter(|(k, _)| k.0 == hub.cfg.home && k.1 == link).map(|(_, s)| s.client).collect();
    if let Some(t) = crate::term::get(hub).filter(|_| !clients.is_empty()) { t.missed(&clients).await; }
}
/// Retire only viewer subscriptions owned by this signed link. Their terminals are kept for a while: the window may come back (term/mod.rs `KEPT`).
pub async fn peer_lost(hub: &Arc<Hub>, link: &str) {
    let clients = {
        let mut table = subs().lock().unwrap();
        let mut clients = Vec::new();
        table.retain(|(home, owner, _), sub| {
            if home != &hub.cfg.home || owner != link { return true; }
            clients.push(sub.client);
            false
        });
        clients
    };
    for client in clients {
        if let Some(t) = crate::term::get(hub) { t.lose_machine_shells(client, link).await; }
        hub.detach(client);
    }
}
/// `viewer.drop {sub, keep?}`: the window left: its watches stop and its outbox goes. `keep`: it did not close its terminals, it is only gone; they are
/// kept for a while, as when its line is lost.
pub async fn drop_sub(hub: &Arc<Hub>, link: &str, p: &Value) -> Value {
    let sub = p["sub"].as_u64().unwrap_or(0);
    let gone = subs().lock().unwrap().remove(&(hub.cfg.home.clone(), link.to_string(), sub));
    if let Some(s) = gone {
        if let Some(t) = crate::term::get(hub) { if p["keep"] == true { t.lose_machine_shells(s.client, link).await } else { t.close_machine_shells(s.client).await } }
        let mut c = Conn { local_view_socket: false, sent: vec![], client: s.client, gen: "far".into(), view_id: String::new(), target: Value::Null, cbor: false, lastrev: 0 };
        let _ = hub.request_here(&mut c, &json!({"id": 0, "m": "kicad.watch", "p": {"kind": ""}})).await;
        hub.detach(s.client);
    }
    json!({"t":"reply","ok":true})
}
/// The frames of a pull as pushes to a client: JSON frames and binary frames, in order.
pub fn frames_of(body: &Value) -> Vec<Out> {
    use base64::Engine;
    body["frames"].as_array().into_iter().flatten().filter_map(|f| {
        if let Some(j) = f.get("j") { Some(Out::Value(j.clone())) }
        else { f["r"].as_str().and_then(|r| base64::engine::general_purpose::STANDARD.decode(r).ok()).map(Out::Raw) }
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The connection ends after the second part of a picture. The next one brings it whole and byte for byte, and nothing of the first half shows.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_picture_cut_between_its_parts_comes_whole_on_the_next_connection() {
        use crate::{
            api::{Caller, Fut, RpcHandler},
            net::{farstore::FarStore, farsync::FarSync, peering::tests::{know, link_by_code, node_extra}, peerws, rpc::Router},
        };
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        struct Picture(Vec<u8>);
        impl RpcHandler for Picture {
            fn methods(&self) -> &'static [&'static str] { &["kicad.watch"] }
            fn call<'a>(&'a self, hub: &'a Arc<Hub>, who: &'a Caller, id: &'a Value, _m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
                Box::pin(async move {
                    if !p["kind"].as_str().unwrap_or("").is_empty() { hub.push_raw(who.client, self.0.clone()); }
                    vec![json!({"t":"reply","id":id,"ok":true,"result":{"root":p["root"],"keys":["0|/proj|"]}})]
                })
            }
        }
        let a = node_extra("fv-cut-a", false, false, None).await;
        let b = node_extra("fv-cut-b", false, false, None).await;
        know(&a, &b);
        know(&b, &a);
        let link = link_by_code(&a, &b).await;
        let mut x = 1u64;
        let picture: Vec<u8> = (0..3 << 19).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect();
        a.hub.register_rpc(Arc::new(Picture(picture.clone())));
        let sa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone());
        let sb = FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone());
        b.hub.set_far_router(Arc::new(Router::with_copy(sb.clone(), false)));
        peerws::start(&a.hub, sa.clone());
        peerws::start(&b.hub, sb.clone());

        let la = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let to_a = la.local_addr().unwrap();
        let ha = a.hub.clone();
        let srv = tokio::spawn(async move { while let Ok((s, _)) = la.accept().await { let h = ha.clone(); tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; }); } });
        // The road between them: the first connection ends once 600 KB came from the owner, so in the third part of 256 KB.
        let road = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", road.local_addr().unwrap());
        let ends = Arc::new(AtomicUsize::new(0));
        let e2 = ends.clone();
        let cut = tokio::spawn(async move {
            let mut nth = 0;
            while let Ok((c, _)) = road.accept().await {
                nth += 1;
                let (first, ends) = (nth == 1, e2.clone());
                tokio::spawn(async move {
                    let (mut cr, mut cw) = c.into_split();
                    let (mut ar, mut aw) = tokio::net::TcpStream::connect(to_a).await.unwrap().into_split();
                    let up = tokio::spawn(async move { let _ = tokio::io::copy(&mut cr, &mut aw).await; });
                    let (mut buf, mut n) = (vec![0; 16 << 10], 0);
                    while let Ok(k) = ar.read(&mut buf).await {
                        if k == 0 || cw.write_all(&buf[..k]).await.is_err() { break }
                        n += k;
                        if first && n > 600 << 10 { ends.fetch_add(1, Ordering::SeqCst); break }
                    }
                    up.abort();
                });
            }
        });
        let dial = || { let (hb, sb, l, u) = (b.hub.clone(), sb.clone(), link.clone(), url.clone()); tokio::spawn(async move { let _ = peerws::connect_outbound(hb, sb, l, u).await; }) };
        let up = || async { for _ in 0..200 { if peerws::connected(&a.home, &link) && peerws::connected(&b.home, &link) { return } tokio::time::sleep(Duration::from_millis(30)).await } panic!("not connected") };

        let first = dial();
        up().await;
        let client = b.hub.fresh_client();
        let mut ob = b.hub.attach(client);
        let mut c = Conn { local_view_socket: false, sent: vec![], client, gen: "t".into(), view_id: String::new(), target: Value::Null, cbor: false, lastrev: 0 };
        let _ = b.hub.request(&mut c, &json!({"id": 1, "m": "kicad.watch", "p": {"kind":"board","root":"/proj","path":"","on": link}})).await;
        tokio::time::timeout(Duration::from_secs(20), first).await.expect("the first connection ends").unwrap();
        assert_eq!(ends.load(Ordering::SeqCst), 1, "cut between the parts");
        for _ in 0..200 { if !peerws::connected(&a.home, &link) && !peerws::connected(&b.home, &link) { break } tokio::time::sleep(Duration::from_millis(30)).await }
        while let Ok(o) = ob.try_recv() { assert!(!matches!(o, Out::Raw(_)), "half a picture was shown") }

        let second = dial();
        up().await;
        let got = loop {
            if let Out::Raw(r) = tokio::time::timeout(Duration::from_secs(20), ob.recv()).await.expect("the picture comes").unwrap() { break r }
        };
        assert!(got == picture, "{} bytes of {}", got.len(), picture.len());
        assert_eq!(ends.load(Ordering::SeqCst), 1);
        second.abort(); cut.abort(); srv.abort();
    }

    /// Real two-hub paired `/far/ws` E2E:
    /// 1. Open remote viewer over persistent `/far/ws` -> binary `VRaw` & `VJson` frames arrive with zero `viewer.pull`.
    /// 2. Live file-edit reload on Hub A -> updated frames push to Hub B over `/far/ws`.
    /// 3. Tab switch from remote -> local -> Hub B immediately drops remote sub on Hub A (`active_count == 0`) and drops any late stale frames.
    /// 4. Client disconnect (`Hub::detach`) -> Hub B drops remote sub on Hub A (zero leak).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn two_hub_far_ws_viewer_open_live_reload_tab_switch_and_detach() {
        use crate::{
            api::{Caller, Fut, RpcHandler},
            net::{
                farstore::FarStore,
                farsync::FarSync,
                peering::tests::{know, link_by_code, node_extra},
                peerws,
                rpc::Router,
            },
        };
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct LiveViewer {
            watchers: Arc<Mutex<Vec<u64>>>,
            calls: Arc<AtomicUsize>,
        }
        impl RpcHandler for LiveViewer {
            fn methods(&self) -> &'static [&'static str] { &["kicad.watch", "kicad.info"] }
            fn call<'a>(&'a self, hub: &'a Arc<Hub>, who: &'a Caller, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
                let watchers = self.watchers.clone();
                let calls = self.calls.clone();
                let (m, p, id, client) = (m.to_string(), p.clone(), id.clone(), who.client);
                Box::pin(async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    if m == "kicad.watch" {
                        let kind = p["kind"].as_str().unwrap_or("");
                        if kind.is_empty() {
                            watchers.lock().unwrap().retain(|c| *c != client);
                            return vec![json!({"t":"reply","id":id,"ok":true,"result":{}})];
                        }
                        {
                            let mut w = watchers.lock().unwrap();
                            if !w.contains(&client) {
                                w.push(client);
                            }
                        }
                        hub.push(client, json!({"t":"plot","key":"0|/proj|","rev":1,"src":"owner-v1"}));
                        hub.push_raw(client, vec![0xCA, 0xFE, 0x01]);
                        return vec![json!({"t":"reply","id":id,"ok":true,"result":{"root":p["root"],"keys":["0|/proj|"]}})];
                    }
                    vec![json!({"t":"reply","id":id,"ok":true,"result":{"info":"U1 STM32"}})]
                })
            }
        }

        let a = node_extra("fv-ws-a", false, false, None).await;
        let b = node_extra("fv-ws-b", false, false, None).await;
        know(&a, &b);
        know(&b, &a);
        let link = link_by_code(&a, &b).await;

        let watchers = Arc::new(Mutex::new(Vec::<u64>::new()));
        let calls = Arc::new(AtomicUsize::new(0));
        a.hub.register_rpc(Arc::new(LiveViewer { watchers: watchers.clone(), calls: calls.clone() }));

        let sa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone());
        let sb = FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone());
        b.hub.set_far_router(Arc::new(Router::with_copy(sb.clone(), false)));
        peerws::start(&a.hub, sa.clone());
        peerws::start(&b.hub, sb.clone());

        let la = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url_a = format!("http://127.0.0.1:{}", la.local_addr().unwrap().port());
        let ha = a.hub.clone();
        let srv = tokio::spawn(async move {
            loop {
                let Ok((s, _)) = la.accept().await else { break };
                let h = ha.clone();
                tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; });
            }
        });
        let (hb, sb2, l2) = (b.hub.clone(), sb.clone(), link.clone());
        let conn = tokio::spawn(async move { let _ = peerws::connect_outbound(hb, sb2, l2, url_a).await; });
        for _ in 0..100 {
            if peerws::connected(&a.home, &link) && peerws::connected(&b.home, &link) { break }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert!(peerws::connected(&a.home, &link) && peerws::connected(&b.home, &link), "/far/ws connected");

        // 1. Open remote viewer from Hub B client
        let client = b.hub.fresh_client();
        let mut ob = b.hub.attach(client);
        let mut c = Conn { local_view_socket: false, sent: vec![], client, gen: "t".into(), view_id: String::new(), target: Value::Null, cbor: false, lastrev: 0 };
        let _ = b.hub.request(&mut c, &json!({"id": 1, "m": "kicad.watch", "p": {"kind":"board","root":"/proj","path":"","on": link}})).await;

        let (mut got_reply, mut got_plot, mut got_raw) = (false, false, false);
        let deadline = std::time::Instant::now() + Duration::from_secs(6);
        while std::time::Instant::now() < deadline && !(got_reply && got_plot && got_raw) {
            match tokio::time::timeout(Duration::from_secs(2), ob.recv()).await {
                Ok(Some(Out::Value(f))) if f["t"] == "reply" && f["id"] == 1 => { assert_eq!(f["ok"], true); got_reply = true; }
                Ok(Some(Out::Value(f))) if f["t"] == "plot" && f["rev"] == 1 => { got_plot = true; }
                Ok(Some(Out::Raw(r))) if r == vec![0xCA, 0xFE, 0x01] => { got_raw = true; }
                _ => {}
            }
        }
        assert!(got_reply && got_plot && got_raw, "initial remote viewer frames over /far/ws");
        assert_eq!(active_count(&a.home, &link), 1, "owner holds 1 active remote sub");

        // 2. Live file-edit reload on Hub A pushes updated frames directly over /far/ws
        let owner_client = watchers.lock().unwrap()[0];
        a.hub.push(owner_client, json!({"t":"plot","key":"0|/proj|","rev":2,"src":"owner-v2"}));
        a.hub.push_raw(owner_client, vec![0xCA, 0xFE, 0x02]);
        let (mut got_v2_json, mut got_v2_raw) = (false, false);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !(got_v2_json && got_v2_raw) {
            match tokio::time::timeout(Duration::from_secs(2), ob.recv()).await {
                Ok(Some(Out::Value(f))) if f["t"] == "plot" && f["rev"] == 2 => { got_v2_json = true; }
                Ok(Some(Out::Raw(r))) if r == vec![0xCA, 0xFE, 0x02] => { got_v2_raw = true; }
                _ => {}
            }
        }
        assert!(got_v2_json && got_v2_raw, "live file-edit reload frames pushed over /far/ws");

        // A picture larger than the relay's 1 MiB goes in parts: whole, before what was pushed after it, over the same socket.
        let mut x = 1u64;
        let big: Vec<u8> = (0..3 << 20).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect();
        a.hub.push_raw(owner_client, big.clone());
        a.hub.push_raw(owner_client, vec![0xCA, 0xFE, 0x03]);
        let mut got = vec![];
        while got.len() < 2 {
            if let Out::Raw(r) = tokio::time::timeout(Duration::from_secs(20), ob.recv()).await.expect("the picture comes").unwrap() { got.push(r) }
        }
        assert!(got[0] == big && got[1] == [0xCA, 0xFE, 0x03]);

        // 3. Tab switch from remote -> local drops remote sub and blocks any late stale frames
        let _ = b.hub.request(&mut c, &json!({"id": 2, "m": "kicad.watch", "p": {"kind":"board","root":"/local-proj","path":""}})).await;
        assert!(!b.hub.far_watching(client, &link), "client is no longer watching remote link");
        // Simulate a late stale frame pushed directly over /far/ws for this client
        assert!(peerws::push_viewer_json(&a.home, &link, client, &json!({"t":"plot","key":"0|/proj|","rev":999,"stale":true})));
        tokio::time::sleep(Duration::from_millis(200)).await;
        while let Ok(f) = ob.try_recv() {
            if let Out::Value(v) = f {
                assert_ne!(v["stale"], true, "stale remote frame must never reach client after tab switch");
            }
        }
        for _ in 0..40 {
            if active_count(&a.home, &link) == 0 { break }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(active_count(&a.home, &link), 0, "tab switch dropped remote sub on owner");

        // 4. Re-open remote viewer, then detach client -> owner sub drops to 0 cleanly
        let _ = b.hub.request(&mut c, &json!({"id": 3, "m": "kicad.watch", "p": {"kind":"board","root":"/proj","path":"","on": link}})).await;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if let Ok(Some(Out::Value(f))) = tokio::time::timeout(Duration::from_millis(200), ob.recv()).await {
                if f["t"] == "reply" && f["id"] == 3 { break }
            }
        }
        assert_eq!(active_count(&a.home, &link), 1);
        b.hub.detach(client);
        for _ in 0..40 {
            if active_count(&a.home, &link) == 0 { break }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(active_count(&a.home, &link), 0, "client detach dropped remote sub on owner");

        conn.abort();
        srv.abort();
    }

    /// Real two-hub `/far/ws` disconnect & reconnect recovery E2E:
    /// Dropping the `/far/ws` socket while a remote viewer and a `farwatch` design watcher are active,
    /// editing a design file during the outage, then reconnecting `/far/ws`:
    /// - `farwatch::changed` wakes immediately on reconnect (<3s, not 30s RENEW) with the new signature.
    /// - The remote viewer automatically replays its watch and receives fresh frames over the new socket.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn two_hub_far_ws_disconnect_reconnect_revives_viewer_and_farwatch() {
        use crate::{
            api::{Caller, Fut, RpcHandler},
            net::{
                farstore::FarStore,
                farsync::FarSync,
                farwatch,
                peering::tests::{know, link_by_code, node_extra},
                peerws,
                rpc::Router,
            },
        };
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct ReconnectViewer(Arc<AtomicUsize>);
        impl RpcHandler for ReconnectViewer {
            fn methods(&self) -> &'static [&'static str] { &["kicad.watch"] }
            fn call<'a>(&'a self, hub: &'a Arc<Hub>, who: &'a Caller, id: &'a Value, _m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
                let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
                let (id, p, client) = (id.clone(), p.clone(), who.client);
                Box::pin(async move {
                    if !p["kind"].as_str().unwrap_or("").is_empty() {
                        hub.push(client, json!({"t":"plot","key":"0|/proj|","gen":n}));
                        hub.push_raw(client, vec![0xBE, 0xEF, n as u8]);
                    }
                    vec![json!({"t":"reply","id":id,"ok":true,"result":{"root":p["root"],"gen":n}})]
                })
            }
        }

        let a = node_extra("fv-rec-a", false, false, None).await;
        let b = node_extra("fv-rec-b", false, false, None).await;
        know(&a, &b);
        know(&b, &a);
        let link = link_by_code(&a, &b).await;

        let proj = a.home.join("proj");
        std::fs::create_dir_all(proj.join("mech")).unwrap();
        std::fs::write(proj.join("mech/case.sc"), b"v1").unwrap();
        a.hub.commit(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":proj.to_string_lossy(),"at":1})).await.unwrap();

        let watch_calls = Arc::new(AtomicUsize::new(0));
        a.hub.register_rpc(Arc::new(ReconnectViewer(watch_calls.clone())));

        let sa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone());
        let sb = FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone());
        b.hub.set_far_router(Arc::new(Router::with_copy(sb.clone(), false)));
        peerws::start(&a.hub, sa.clone());
        peerws::start(&b.hub, sb.clone());

        let la = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url_a = format!("http://127.0.0.1:{}", la.local_addr().unwrap().port());
        let ha = a.hub.clone();
        let srv = tokio::spawn(async move {
            loop {
                let Ok((s, _)) = la.accept().await else { break };
                let h = ha.clone();
                tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; });
            }
        });

        let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_url = format!("http://{}",proxy.local_addr().unwrap());
        let upstream = url_a.trim_start_matches("http://").to_owned();
        let wire = tokio::spawn(async move {
            let (mut downstream,_) = proxy.accept().await.unwrap();
            let mut upstream = tokio::net::TcpStream::connect(upstream).await.unwrap();
            tokio::io::copy_bidirectional(&mut upstream,&mut downstream).await
        });
        let (hb, sb2, l2, u2) = (b.hub.clone(), sb.clone(), link.clone(), proxy_url);
        let conn1 = tokio::spawn(async move { let _ = peerws::connect_outbound(hb, sb2, l2, u2).await; });
        for _ in 0..100 {
            if peerws::connected(&a.home, &link) && peerws::connected(&b.home, &link) { break }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert!(peerws::connected(&a.home, &link) && peerws::connected(&b.home, &link));

        // Start both a remote viewer watch AND a farwatch::changed waiter
        let client = b.hub.fresh_client();
        let mut ob = b.hub.attach(client);
        let mut c = Conn { local_view_socket: false, sent: vec![], client, gen: "t".into(), view_id: String::new(), target: Value::Null, cbor: false, lastrev: 0 };
        let _ = b.hub.request(&mut c, &json!({"id": 10, "m": "kicad.watch", "p": {"kind":"board","root":"/proj","path":"","on": link}})).await;
        let mut got_gen1 = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !got_gen1 {
            if let Ok(Some(Out::Value(f))) = tokio::time::timeout(Duration::from_millis(300), ob.recv()).await {
                if f["t"] == "plot" && f["gen"] == 1 { got_gen1 = true; }
            }
        }
        assert!(got_gen1, "initial viewer plot gen=1 arrived");

        let sig0 = farwatch::changed(&b.hub, &link, "p1", "solidcraft", "").await.unwrap();
        let (hb_w, l_w, sig0_c) = (b.hub.clone(), link.clone(), sig0.clone());
        let fw_task = tokio::spawn(async move { farwatch::changed(&hb_w, &l_w, "p1", "solidcraft", &sig0_c).await });
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(!fw_task.is_finished());

        #[cfg(unix)]
        let shell_pid = {
            crate::term::start(a.hub.clone());
            let opened = b.hub.far_ask(client,"machine.term.new",&json!({"on":link,"cols":80,"rows":24})).await.unwrap();
            assert_eq!(opened["result"]["on"],link,"{opened}");
            let file = a.home.join("shell-pid");
            let write = b.hub.far_ask(client,"machine.term.write",&json!({"thread":opened["result"]["key"],"text":format!("echo $$ > '{}'\n",file.display())})).await.unwrap();
            assert_eq!(write["ok"],true,"{write}");
            tokio::time::timeout(Duration::from_secs(5),async {
                loop {
                    if let Some(pid) = std::fs::read_to_string(&file).ok().and_then(|s|s.trim().parse::<u32>().ok()) { break pid }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }).await.unwrap()
        };
        wire.abort();
        let _ = wire.await;
        for _ in 0..100 {
            if !peerws::connected(&a.home, &link) { break }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        // The program outlives the line, and ends when nobody has come back for it in ten minutes.
        #[cfg(unix)]
        {
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert!(crate::plat::proc::alive(shell_pid), "the program outlives the line");
            let t = crate::term::get(&a.hub).unwrap();
            for _ in 0..crate::term::KEPT { t.age().await }
        }
        #[cfg(unix)]
        tokio::time::timeout(Duration::from_secs(5),async {
            while crate::plat::proc::alive(shell_pid) { tokio::time::sleep(Duration::from_millis(20)).await; }
        }).await.expect("remote PTY child reaped when nobody came back for it");
        for _ in 0..100 {
            if !peerws::connected(&a.home, &link) && !peerws::connected(&b.home, &link) { break }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert!(!peerws::connected(&a.home, &link) && !peerws::connected(&b.home, &link), "disconnected cleanly");
        conn1.abort();

        // Wait 1.1s so the signed WS upgrade timestamp advances past replay window, and edit file on Hub A while disconnected
        tokio::time::sleep(Duration::from_millis(1100)).await;
        std::fs::write(proj.join("mech/case.sc"), b"v2-during-disconnect").unwrap();

        // Reconnect /far/ws
        let (hb3, sb3, l3, u3) = (b.hub.clone(), sb.clone(), link.clone(), url_a.clone());
        let conn2 = tokio::spawn(async move { let _ = peerws::connect_outbound(hb3, sb3, l3, u3).await; });
        for _ in 0..100 {
            if peerws::connected(&a.home, &link) && peerws::connected(&b.home, &link) { break }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert!(peerws::connected(&a.home, &link) && peerws::connected(&b.home, &link), "reconnected");

        // 1. farwatch::changed wakes immediately on reconnect (well under 30s RENEW)
        let sig1 = tokio::time::timeout(Duration::from_secs(5), fw_task)
            .await
            .expect("farwatch woke promptly on reconnect")
            .unwrap()
            .unwrap();
        assert_ne!(sig1, sig0);

        // 2. Remote viewer automatically replayed its watch and received fresh gen >= 2 plot frames
        let mut got_replayed = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !got_replayed {
            if let Ok(Some(Out::Value(f))) = tokio::time::timeout(Duration::from_millis(300), ob.recv()).await {
                if f["t"] == "plot" && f["gen"].as_u64().unwrap_or(0) >= 2 {
                    got_replayed = true;
                }
            }
        }
        assert!(got_replayed, "remote viewer automatically recovered and received fresh plot frames after reconnect");

        b.hub.detach(client);
        conn2.abort();
        srv.abort();
    }
}
