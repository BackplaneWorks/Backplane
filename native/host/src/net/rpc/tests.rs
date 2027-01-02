//! Two throwaway hubs over loopback: A owns a thread "t" and answers /far/rpc; B is the machine whose client asks about "<link>~t". No real peers.
use super::*;
use crate::api::{Caller, RpcHandler};
use crate::net::peering::tests::{know, link_by_code, live_ids, node_extra, settle, url, Extra, Node};
use crate::net::{botnet, farstore::FarStore, feed::Feed};
use std::sync::Mutex;

/// A side records what it was asked (params as its handler saw them) and answers with a thread.
struct Rec(&'static [&'static str], Mutex<Vec<(String, Value)>>);
impl Rec { fn new(ms: &'static [&'static str]) -> Arc<Rec> { Arc::new(Rec(ms, Default::default())) } fn seen(&self) -> Vec<(String, Value)> { self.1.lock().unwrap().clone() } }
impl RpcHandler for Rec {
    fn methods(&self) -> &'static [&'static str] { self.0 }
    fn call<'a>(&'a self, _h: &'a Arc<Hub>, _w: &'a Caller, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move { self.1.lock().unwrap().push((m.to_string(), p.clone())); vec![json!({"t":"reply","id":id,"ok":true,"result":{"thread":p["thread"]}, "thread": p["thread"]})] })
    }
}
/// What the other machine's answer says of the link: only its one sentence for a removed link counts, and any other answer takes it back.
#[tokio::test] async fn only_the_refusal_of_a_removed_link_says_so() {
    let (b, _) = side("rpc-unlisted", false, false).await;
    let after = |code: u16, body: &str| { let (h, r) = (b.hub.clone(), botnet::Resp { code, body: body.to_string() }); async move { told(&h, "p1", r).await; h.mirrors().unlisted("p1") } };
    let gone = crate::net::peering::UNLISTED;
    // a clock that is off, a signature that is not right, an older version, a machine that shares nothing: none of them is a removal
    for (code, body) in [(401, "bad or stale signature"), (401, "already seen"), (401, "unknown sender"), (403, gone), (403, "threads are shared with the owner's own machines"), (500, gone), (404, ""), (0, "")] {
        assert!(!after(code, body).await, "{code} {body}");
    }
    assert!(after(401, gone).await);
    assert!(after(0, "").await && after(503, "").await, "no answer changes nothing");
    assert!(!after(200, "{}").await, "it answers as before: taken back");
}
const ALL: &[&str] = &["thread.rename", "thread.delete", "project.remove", "fs.list", "turn.start", "setting.set"];
/// A hub with a FarSync, its /far/rpc served (after `hang`, a peer that never answers in time), and a router installed.
async fn side(tag: &str, with_feed: bool, hang: bool) -> (Node, Arc<FarSync>) { side_with(tag, with_feed, hang, false).await }
async fn side_with(tag: &str, with_feed: bool, hang: bool, copy: bool) -> (Node, Arc<FarSync>) {
    let slot: Arc<Mutex<Option<Arc<FarSync>>>> = Arc::new(Mutex::new(None)); let s2 = slot.clone();
    let extra: Extra = Arc::new(move |hub, req| { let s = s2.lock().unwrap().clone(); Box::pin(async move {
        let s = s?; if req.route() != "/far/rpc" || req.method != "POST" { return None }
        if hang { tokio::time::sleep(std::time::Duration::from_secs(30)).await }
        Some(serve_with(false, &s, &hub, &req).await) }) });
    let n = node_extra(tag, false, false, Some(extra)).await;
    if with_feed { n.hub.commit(&json!({"$":"ThreadCreated","id":"t","project":"","title":"T","env":"","branch":"","worktree":"","provider":"claude","model":"","at":1})).await.unwrap(); }
    let fs = FarSync::new(FarStore::open(&n.home).unwrap(), n.p.clone());
    if with_feed { let feed = Feed::new(); feed.start(&n.hub).await; let _ = fs.feed.set(feed); }
    n.hub.set_far_router(Arc::new(Router::with_copy(fs.clone(), copy))); // (a router is installed once: a copy is chosen here)
    *slot.lock().unwrap() = Some(fs.clone());
    (n, fs)
}
#[cfg(unix)]
#[tokio::test]
async fn short_write_never_answers_queued_for_an_unsaved_message() {
    use crate::store::short_write;
    if !short_write::child() { return }
    let (a, _) = side("queue-source", false, false).await;
    let (b, sync) = side("queue-here", false, false).await;
    let l = link(&a, &b, true).await;
    let file = b.home.join("far-sends.json");
    let out = Outbox::open(Some(file.clone()));
    let router = Router::with_outbox(sync, false, out.clone());
    router.working.store(true, Relaxed); // inspect the held list before delivery
    let params = |id| json!({"thread":format!("{l}~t"),"msg":id,"text":"keep this"});
    let ask = async |p: &Value| { router.hold(&b.hub, &json!(1), "turn.start", p).await.unwrap() };
    assert_eq!(ask(&params("first")).await["ok"], true);
    let before = std::fs::read(&file).unwrap();
    let cap = short_write::limit(32);
    let reply = ask(&params("later")).await;
    drop(cap);
    assert_eq!(std::fs::read(&file).unwrap(), before);
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(!reply["error"].as_str().unwrap().is_empty());
    assert_eq!(out.items().len(), 1);
    assert_eq!(ask(&params("later")).await["ok"], true);
    assert_eq!(ask(&params("later")).await["ok"], true);
    assert_eq!(Outbox::open(Some(file.clone())).items().len(), 2);
    let cap = short_write::limit(32);
    let removed = out.remove(&format!("{l}~t"), "first");
    drop(cap);
    assert!(removed.is_err());
    assert_eq!(out.items(), Outbox::open(Some(file)).items());
}

async fn link(a: &Node, b: &Node, own: bool) -> String {
    know(a, b); know(b, a);
    let id = link_by_code(b, a).await; assert_eq!(live_ids(b), vec![id.clone()]);
    if !own { for n in [a, b] { n.hub.commit(&json!({"$":"SettingSet","key":format!("peer.own.{id}"),"value":"","at":3})).await.unwrap(); } settle().await; }
    id
}
/// A client of `b` asks; the reply is the frame returned or, for a request sent on, the one pushed to its connection.
async fn ask(b: &Node, id: u64, m: &str, p: Value) -> Value {
    let client = b.hub.fresh_client(); let mut ob = b.hub.attach(client);
    let mut c = Conn { local_view_socket: false, sent: vec![], client, gen: "t".into(), view_id: String::new(), target: Value::Null, cbor: false, lastrev: 0 };
    if let Some(v) = b.hub.request(&mut c, &json!({"id": id, "m": m, "p": p})).await.into_iter().find(|v| v["t"] == "reply") { return v }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match tokio::time::timeout(left, ob.recv()).await {
            Ok(Some(crate::hub::Out::Value(v))) if v["t"] == "reply" && v["id"] == id => return v,
            Ok(Some(_)) => continue,
            o => panic!("no reply (timeout or other frame): {}", o.is_ok()),
        }
    }
}
async fn signed(from: &Node, to: &Node, link: &str, body: Value) -> botnet::Resp {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    botnet::to_peer(&from.home, &url(to), link, now, "/far/rpc", true, &body.to_string()).await
}

#[tokio::test] async fn far_route_goes_home_and_the_reply_comes_back_as_ours() {
    let (a, _fa) = side("ra1", true, false).await; let (b, _fb) = side("rb1", false, false).await;
    let rec = Rec::new(ALL); a.hub.register_rpc(rec.clone());
    let l = link(&a, &b, true).await;
    let r = ask(&b, 7, "thread.rename", json!({"thread": format!("{l}~t"), "title": "New"})).await;
    assert_eq!(r["ok"], true, "{r}"); assert_eq!(r["id"], 7, "the caller's request id");
    assert_eq!(r["thread"], format!("{l}~t"), "the thread a reply names is the id here");
    let got = rec.seen();
    assert_eq!(got.len(), 1, "{got:?}"); assert_eq!(got[0].1["thread"], "t", "the owner takes its own ids"); assert_eq!(got[0].1["title"], "New");
}
#[tokio::test] async fn far_allowed_only_methods_and_far_no_delete() {
    let (a, _fa) = side("ra3", true, false).await; let (b, _fb) = side("rb3", false, false).await;
    let rec = Rec::new(ALL); a.hub.register_rpc(rec.clone());
    let l = link(&a, &b, true).await;
    // the asker refuses what Fr.methods lacks, and nothing is sent
    let r = ask(&b, 1, "thread.delete", json!({"thread": format!("{l}~t")})).await;
    assert_eq!(r["ok"], false); assert_eq!(r["error"], "that is done on its own machine");
    assert!(rec.seen().is_empty(), "never sent: a linked machine cannot delete");
    // the owner's own check, straight from an own machine's signed request (the asker's refusal is not what stops it)
    for (m, p) in [("setting.set", json!({"key":"k","value":"v"})), ("thread.delete", json!({"thread":"t"}))] {
        let r = signed(&b, &a, &l, json!({"id":0,"m":m,"p":p})).await;
        assert_eq!(r.code, 403, "{m}: {}", r.body);
    }
    // a thread it does not have, and a project that is not its own
    let r = ask(&b, 2, "thread.rename", json!({"thread": format!("{l}~nope"), "title": "x"})).await;
    assert_eq!(r["ok"], false); assert!(r["error"].as_str().unwrap().starts_with("that machine did not take it"), "{r}");
    assert_eq!(signed(&b, &a, &l, json!({"id":0,"m":"project.remove","p":{"project":"p"}})).await.code, 403);
    assert!(rec.seen().is_empty(), "nothing ran on the owner");
}
#[tokio::test] async fn far_a_request_run_for_a_linked_machine_is_never_sent_onward() {
    // both hubs route; `on` is not renamed on the way, so a router on the owner would send fs.list {on:L} straight back
    let (a, _fa) = side("ra6", true, false).await; let (b, _fb) = side("rb6", false, false).await;
    let (ra, rb) = (Rec::new(ALL), Rec::new(ALL)); a.hub.register_rpc(ra.clone()); b.hub.register_rpc(rb.clone());
    let l = link(&a, &b, true).await;
    let r = ask(&b, 5, "fs.list", json!({"on": l, "path": "/"})).await;
    assert_eq!(r["ok"], true, "{r}"); assert_eq!(r["id"], 5);
    assert_eq!(ra.seen().len(), 1, "it ran once on the owner"); assert!(rb.seen().is_empty(), "and never on the asker");
    // an own machine's request that names an id elsewhere is run here or refused, never relayed
    let r = signed(&b, &a, &l, json!({"id":0,"m":"thread.rename","p":{"thread":"t","project":"x~p","title":"y"}})).await;
    assert_eq!(r.code, 200, "{}", r.body);
    assert_eq!(ra.seen().len(), 2); assert_eq!(ra.seen()[1].1["project"], "x~p", "run here with the params as they came");
    assert!(rb.seen().is_empty());
}
#[tokio::test] async fn far_a_request_to_a_machine_that_does_not_answer_holds_no_connection() {
    let (a, _fa) = side("ra7", true, true).await; let (b, _fb) = side("rb7", false, false).await;
    let l = link(&a, &b, true).await;
    let client = b.hub.fresh_client(); let _ob = b.hub.attach(client);
    let mut c = Conn { local_view_socket: false, sent: vec![], client, gen: "t".into(), view_id: String::new(), target: Value::Null, cbor: false, lastrev: 0 };
    let t = std::time::Instant::now();
    let out = b.hub.request(&mut c, &json!({"id": 1, "m": "thread.rename", "p": {"thread": format!("{l}~t"), "title": "x"}})).await;
    assert!(out.is_empty() && t.elapsed() < std::time::Duration::from_secs(2), "sent on, nothing to wait for: {out:?} {:?}", t.elapsed());
    // the same connection's next request is answered at once
    let out = b.hub.request(&mut c, &json!({"id": 2, "m": "nope.nothing", "p": {}})).await;
    assert_eq!(out.len(), 1); assert_eq!(out[0]["id"], 2); assert!(t.elapsed() < std::time::Duration::from_secs(3));
    // and only so many wait at once
    let mut last = Value::Null;
    for i in 10..30u64 { let o = b.hub.request(&mut c, &json!({"id": i, "m": "thread.rename", "p": {"thread": format!("{l}~t"), "title": "x"}})).await; if let Some(v) = o.into_iter().next() { last = v; break } }
    assert_eq!(last["error"], "too many requests to other machines are waiting");
}
#[tokio::test] async fn far_rpc_is_for_the_owners_own_signed_machines_only() {
    let (a, _fa) = side("ra4", true, false).await; let (b, _fb) = side("rb4", false, false).await;
    let l = link(&a, &b, false).await; // linked, but not the owner's
    let body = json!({"id":0,"m":"thread.rename","p":{"thread":"t","title":"x"}});
    let un = botnet::plain(&format!("{}/far/rpc", url(&a))).await; assert_eq!(un.code, 401, "{}", un.body);
    let r = signed(&b, &a, &l, body).await;
    assert_eq!(r.code, 403, "{}", r.body);
}

#[tokio::test] async fn far_a_hub_on_a_copy_takes_no_far_rpc() {
    let (a, fa) = side("ra8", true, false).await;
    let p = PReq { method: "POST".into(), target: "/far/rpc".into(), headers: vec![], body: b"{}".to_vec(), trusted: false, own_device: false , peer: String::new()};
    let r = serve_with(true, &fa, &a.hub, &p).await;
    assert_eq!(r.status, "403 Forbidden"); assert_eq!(String::from_utf8_lossy(&r.body), "a hub on a copied log does not take /far/rpc");
    // (not left to the missing secret: the same request without the gate is refused for another reason)
    assert_eq!(serve_with(false, &fa, &a.hub, &p).await.status, "401 Unauthorized");
}
#[tokio::test]
async fn uber_sync_replicates_both_ways_and_retries_without_duplicate_ops() {
    struct Idle;
    impl crate::bots::Inbox for Idle {
        fn deliver<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str, _: Option<(String, String, String)>) -> Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
        fn stop<'a>(&'a self, _: &'a str) -> Fut<'a, ()> { Box::pin(async {}) }
        fn ride<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
        fn note<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
    }
    let (a, _) = side("uba", false, false).await;
    let (b, _) = side("ubb", false, false).await;
    let link = link(&a, &b, false).await;
    let denied = signed(&b, &a, &link, json!({"m":"uber.sync","p":{"uid":"u"}})).await;
    assert_eq!(denied.code, 403);
    for (node, mid, term) in [(&a, "ma", 1), (&b, "mb", 2)] {
        node.hub.commit_many(&[
            json!({"$":"SettingSet","key":format!("peer.own.{link}"),"value":"approved","at":1}),
            json!({"$":"SettingSet","key":"machine.id","value":mid,"at":1}),
            json!({"$":"UberSet","bot":"bub","uid":"u","at":1}),
            json!({"$":"UberOp","uid":"u","origin":mid,"n":1,"stamp":format!("000000000{term}.000000.{mid}"),
                "op":crate::bots::uber::b_lease(mid, term),"at":1}),
        ]).await.unwrap();
    }
    let ba = crate::bots::Bots::start_with(a.hub.clone(), Arc::new(Idle)).await;
    let bb = crate::bots::Bots::start_with(b.hub.clone(), Arc::new(Idle)).await;
    let mut peer = None;
    assert_eq!(crate::bots::ubsync::sync_with(&b.hub, &link, &mut peer).await.unwrap(), 1);
    assert_eq!(ba.world().await.lease(), ("mb".into(), 2));
    assert_eq!(bb.world().await.lease(), ("mb".into(), 2));
    let lengths = (a.hub.store.len(), b.hub.store.len());
    assert_eq!(crate::bots::ubsync::sync_with(&b.hub, &link, &mut None).await.unwrap(), 0);
    assert_eq!((a.hub.store.len(), b.hub.store.len()), lengths);
    let finish = json!({"m":"home.finish","p":{"leaseTerm":3,"revive":[
        {"$":"BotSet","id":"bub","name":"Bub","at":1},
        {"$":"UberSet","bot":"bub","uid":"u","at":1}
    ]}});
    for id in 0..2 {
        let mut request = finish.clone();
        request["id"] = json!(id);
        let response = signed(&b, &a, &link, request).await;
        let result: Value = serde_json::from_str(&response.body).unwrap();
        assert_eq!(result["ok"], true, "{result}");
    }
    let world = ba.world().await;
    assert_eq!(world.uber_bot(), "bub");
    assert_eq!(world.lease(), ("ma".into(), 3));
    assert_eq!(world.vv("u", "ma"), 2, "retrying finish keeps the same lease op");

}

#[tokio::test] async fn far_a_hub_on_a_copy_reaches_no_other_machine() {
    let (a, _fa) = side("ra9", true, false).await; let (b, fb) = side_with("rb9", false, false, true).await;
    let rec = Rec::new(ALL); a.hub.register_rpc(rec.clone());
    let l = link(&a, &b, true).await;
    // B is a copy: a request about a thing elsewhere is answered with an error here, at once, and nothing reaches A
    let t = std::time::Instant::now();
    let client = b.hub.fresh_client(); let _ob = b.hub.attach(client);
    let mut c = Conn { local_view_socket: false, sent: vec![], client, gen: "t".into(), view_id: String::new(), target: Value::Null, cbor: false, lastrev: 0 };
    let out = b.hub.request(&mut c, &json!({"id": 4, "m": "thread.rename", "p": {"thread": format!("{l}~t"), "title": "x"}})).await;
    assert_eq!(out.len(), 1); assert_eq!(out[0]["ok"], false); assert_eq!(out[0]["id"], 4);
    assert_eq!(out[0]["error"], "a hub on a copied log does not reach other machines");
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(rec.seen().is_empty() && t.elapsed() < std::time::Duration::from_secs(3), "no connection was made");
    // and the owner.mail transport sends nothing either, even to an own machine
    let lk = Link { sync: fb, hub: Arc::downgrade(&b.hub), copy: true };
    assert_eq!(lk.post(&l, json!({"m":"owner.mail","p":{}}).to_string()).await, None);
}

/// A side's agents, as far as /far/rpc sees them: records what it was asked to run and answers
struct Srv(Mutex<Vec<(String, String, String, Value)>>);
impl crate::api::FarMcp for Srv {
    fn serve<'a>(&'a self, link: &'a str, from: &'a str, tool: &'a str, args: &'a Value) -> Fut<'a, (bool, Value)> {
        Box::pin(async move { self.0.lock().unwrap().push((link.into(), from.into(), tool.into(), args.clone())); (true, json!({"threadId":"t9","state":"started"})) })
    }
}
#[tokio::test] async fn far_mcp_a_tool_call_for_a_thread_runs_on_the_other_machine_for_its_caller_and_only_over_an_own_link() {
    let (a, _fa) = side("rm1", true, false).await; let (b, _fb) = side("rm2", false, false).await;
    let srv = Arc::new(Srv(Default::default())); a.hub.set_far_mcp(srv.clone());
    let l = link(&a, &b, false).await; // linked, not the owner's: nothing is asked and nothing is taken
    assert_eq!(b.hub.far_machines(), vec![], "a link that is not the owner's is no machine");
    assert!(b.hub.far_call(&l, "tb", "thread_launch", &json!({"prompt":"x"})).await.unwrap_err().contains("no machine of yours is linked"));
    let r = signed(&b, &a, &l, json!({"id":0,"m":"mcp.call","p":{"tool":"thread_launch","from":"tb","args":{"prompt":"x"}}})).await; assert_eq!(r.code, 403, "{}", r.body);
    let r = signed(&b, &a, &l, json!({"id":0,"m":"bots.room_post","p":{"room":"r","msg":"m","from":"x","text":"y"}})).await; assert_eq!(r.code, 403, "{}", r.body);
    assert!(srv.0.lock().unwrap().is_empty());
    // the owner's own: B's thread tb launches on A; A runs it for "<link>~tb"
    for n in [&a, &b] { n.hub.commit(&json!({"$":"SettingSet","key":format!("peer.own.{l}"),"value":"pair","at":1})).await.unwrap(); }
    assert_eq!(b.hub.far_machines().len(), 1);
    let (ok, body) = b.hub.far_call(&l, "tb", "thread_launch", &json!({"prompt":"build it","project":"p1"})).await.unwrap();
    assert!(ok); assert_eq!(body["threadId"], "t9");
    assert_eq!(srv.0.lock().unwrap().clone(), vec![(l.clone(), format!("{l}~tb"), "thread_launch".to_string(), json!({"prompt":"build it","project":"p1"}))]);
    // only the tools the owner's machines may call, and only on behalf of a thread there (not one that is itself elsewhere)
    let r = signed(&b, &a, &l, json!({"id":0,"m":"mcp.call","p":{"tool":"secret_run","from":"tb","args":{}}})).await; assert_eq!(r.code, 403, "{}", r.body);
    let r = signed(&b, &a, &l, json!({"id":0,"m":"mcp.call","p":{"tool":"thread_send","from":"x~tb","args":{}}})).await; assert_eq!(r.code, 400, "{}", r.body);
    assert_eq!(srv.0.lock().unwrap().len(), 1);
}

/// A message to a thread elsewhere is held while its machine is down (an Unsent row in the strip with Edit and Remove), one removed never goes, and the rest go,
/// oldest first, once the machine is back; the owner takes a message it took already (a lost answer posted again) once.
#[tokio::test] async fn far_messages_wait_for_their_machine_and_go_when_it_is_back() {
    let down = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let slot: Arc<Mutex<Option<Arc<FarSync>>>> = Arc::new(Mutex::new(None)); let (s2, d2) = (slot.clone(), down.clone());
    let extra: Extra = Arc::new(move |hub, req| { let (s, down) = (s2.lock().unwrap().clone(), d2.load(std::sync::atomic::Ordering::SeqCst)); Box::pin(async move {
        let s = s?; if req.route() != "/far/rpc" || req.method != "POST" { return None }
        if down && !String::from_utf8_lossy(&req.body).contains("peer.") { return Some(HttpReply::text("503 Service Unavailable", "down")) }
        Some(serve_with(false, &s, &hub, &req).await) }) });
    let a = node_extra("rfo-a", false, false, Some(extra)).await;
    a.hub.commit(&json!({"$":"ThreadCreated","id":"t","project":"","title":"T","env":"","branch":"","worktree":"","provider":"claude","model":"","at":1})).await.unwrap();
    let fa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone()); let feed = Feed::new(); feed.start(&a.hub).await; let _ = fa.feed.set(feed);
    a.hub.set_far_router(Arc::new(Router::with_copy(fa.clone(), false))); *slot.lock().unwrap() = Some(fa);
    let rec = Rec::new(ALL); a.hub.register_rpc(rec.clone());
    let (b, fb) = side("rfo-b", false, false).await; let _ = fb;
    let out = Outbox::open(None); b.hub.register_rpc(Arc::new(farsend::Rpc(out.clone())));
    let rb = Arc::new(Router::with_outbox(fb.clone(), false, out.clone()));
    let l = link(&a, &b, true).await;
    // (side() installed a router already; this one with the outbox to look at takes b's requests through `call` directly)
    let th = format!("{l}~t");
    let call = |id: u64, text: &str, msg: &str| { let (rb, hub, th) = (rb.clone(), b.hub.clone(), th.clone()); let p = json!({"thread": th, "text": text, "msg": msg}); async move { rb.call(&hub, 1, &json!(id), "turn.start", &p).await } };
    let r = call(1, "one", "m1").await; assert_eq!((r[0]["ok"].as_bool(), r[0]["result"]["held"].as_bool()), (Some(true), Some(true)), "answered at once: {r:?}");
    // with a picture it was answered "queued" too, and arrived without it: no client may lose one that way
    for p in [json!({"thread": th, "text": "see", "msg": "m9", "attachments": [{"id": "a1", "name": "a.png"}]}), json!({"thread": th, "text": "see", "agentText": "see\n[image: /x/a.png]", "attachments": [{"id": "a1"}]})] {
        let r = rb.call(&b.hub, 1, &json!(9), "turn.start", &p).await; assert_eq!((r[0]["ok"].as_bool(), r[0]["error"].as_str()), (Some(false), Some("Images go to threads on this machine only.")), "{r:?}");
        let r = rb.ask(&b.hub, 1, &json!(9), "turn.start", &p).await.unwrap(); assert_eq!(r["ok"], false, "{r}");
    }
    assert_eq!(out.items().len(), 1, "nothing of it is held: {:?}", out.items());
    call(2, "two", "m2").await;
    // the phones' path (data/1 asks and waits): held the same way, answered at once
    let r = rb.ask(&b.hub, 1, &json!(3), "turn.start", &json!({"thread": th, "text": "three", "msg": "m3"})).await.expect("a thread elsewhere is the router's");
    assert_eq!(r["result"], json!({"held":true,"state":"queued"}), "{r}");
    let mut tag = String::new();
    for _ in 0..100 { tag = out.rows(&th, farsend::now_ms()).first().map(|r| r["tag"].as_str().unwrap_or("").to_string()).unwrap_or_default(); if tag == "Unsent" { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await; }
    assert_eq!(tag, "Unsent", "its machine is down: the strip says so");
    let rows = out.rows(&th, farsend::now_ms()); assert_eq!(rows.len(), 3); assert_eq!(rows[1]["buttons"][1], json!({"label":"Remove","action":"o-remove","value":"m2"}));
    assert!(rec.seen().is_empty(), "nothing reached it");
    // Remove on the second: hub-local (`of` is not renamed, so it is not sent on), and it answers the text (Edit puts it in the draft)
    let r = ask(&b, 9, "outbox.remove", json!({"of": th, "msg": "m2"})).await; assert_eq!((r["ok"].as_bool(), r["result"]["text"].as_str()), (Some(true), Some("two")), "{r}");
    down.store(false, std::sync::atomic::Ordering::SeqCst);
    for _ in 0..200 { if out.items().is_empty() { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await; }
    assert!(out.items().is_empty(), "delivered once the machine is back: {:?}", out.items());
    let seen: Vec<(String, String)> = rec.seen().into_iter().map(|(m, p)| (m, format!("{}/{}", p["thread"].as_str().unwrap_or(""), p["msg"].as_str().unwrap_or("")))).collect();
    assert_eq!(seen, vec![("turn.start".to_string(), "t/m1".to_string()), ("turn.start".to_string(), "t/m3".to_string())], "oldest first, the removed one never");
    // the same message posted again (its answer was lost): taken once
    let again = signed(&b, &a, &l, json!({"id":0,"m":"turn.start","p":{"thread":"t","text":"one","msg":"m1"}})).await; assert_eq!(again.code, 200);
    assert_eq!(rec.seen().len(), 2, "not run twice");
}

/// An agent's thread_send to a thread on a machine that is down waits here (an mcp.call in the far outbox) and goes the moment the machine is back.
#[tokio::test] async fn an_agents_send_to_a_machine_that_is_down_goes_when_it_is_back() {
    struct Mcp(Mutex<Vec<(String, String, Value)>>);
    impl crate::api::FarMcp for Mcp { fn serve<'a>(&'a self, _l: &'a str, from: &'a str, tool: &'a str, args: &'a Value) -> Fut<'a, (bool, Value)> { Box::pin(async move { self.0.lock().unwrap().push((from.to_string(), tool.to_string(), args.clone())); (true, json!({"state":"sent"})) }) } }
    let down = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let slot: Arc<Mutex<Option<Arc<FarSync>>>> = Arc::new(Mutex::new(None)); let (s2, d2) = (slot.clone(), down.clone());
    let extra: Extra = Arc::new(move |hub, req| { let (s, down) = (s2.lock().unwrap().clone(), d2.load(std::sync::atomic::Ordering::SeqCst)); Box::pin(async move {
        let s = s?; if req.route() != "/far/rpc" || req.method != "POST" { return None }
        if down && !String::from_utf8_lossy(&req.body).contains("peer.") { return Some(HttpReply::text("503 Service Unavailable", "down")) }
        Some(serve_with(false, &s, &hub, &req).await) }) });
    let a = node_extra("rfm-a", false, false, Some(extra)).await;
    let fa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone()); *slot.lock().unwrap() = Some(fa);
    let mcp = Arc::new(Mcp(Default::default())); a.hub.set_far_mcp(mcp.clone());
    let (b, fb) = side("rfm-b", false, false).await;
    let out = Outbox::open(None); let rb = Arc::new(Router::with_outbox(fb.clone(), false, out.clone()));
    let l = link(&a, &b, true).await; rb.work(&b.hub);
    out.hold_m(&format!("{l}~t"), &l, "mcp.call", "fs1", json!({"tool":"thread_send","from":"t9","args":{"threadId":"t","text":"look again","_msg":"fs1"}}), farsend::now_ms()).unwrap();
    for _ in 0..60 { if out.items().first().map_or(false, |h| h.state == "away") { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await; }
    assert_eq!(out.rows(&format!("{l}~t"), farsend::now_ms())[0]["tag"], "Unsent"); assert!(mcp.0.lock().unwrap().is_empty());
    down.store(false, std::sync::atomic::Ordering::SeqCst); let back = std::time::Instant::now();
    for _ in 0..200 { if out.items().is_empty() { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await; }
    assert!(out.items().is_empty(), "delivered: {:?}", out.items()); assert!(back.elapsed() < std::time::Duration::from_secs(7), "within a retry of the machine coming back");
    let got = mcp.0.lock().unwrap().clone(); assert_eq!(got.len(), 1); assert!(got[0].0.ends_with("~t9"), "the sender, named as the owner names it: {}", got[0].0);
    assert_eq!((got[0].1.as_str(), got[0].2["text"].as_str(), got[0].2["_msg"].as_str()), ("thread_send", Some("look again"), Some("fs1")));
}

/// Copy.turns: a message held for a thread elsewhere (a far-send a copied home's `far-sends.json` still names) never leaves a copy: its worker does not start, so the
/// owner's machine (the person's real one) starts no turn with it. The same router without the copy switch delivers it, so the switch is the only difference.
#[tokio::test] async fn a_held_far_send_never_leaves_a_copy() {
    for copy in [true, false] {
        let slot: Arc<Mutex<Option<Arc<FarSync>>>> = Arc::new(Mutex::new(None)); let s2 = slot.clone();
        let extra: Extra = Arc::new(move |hub, req| { let s = s2.lock().unwrap().clone(); Box::pin(async move {
            let s = s?; if req.route() != "/far/rpc" || req.method != "POST" { return None }
            Some(serve_with(false, &s, &hub, &req).await) }) });
        let a = node_extra(&format!("rfc-a-{copy}"), false, false, Some(extra)).await;
        a.hub.commit(&json!({"$":"ThreadCreated","id":"t","project":"","title":"T","env":"","branch":"","worktree":"","provider":"claude","model":"","at":1})).await.unwrap();
        let fa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone()); let feed = Feed::new(); feed.start(&a.hub).await; let _ = fa.feed.set(feed);
        a.hub.set_far_router(Arc::new(Router::with_copy(fa.clone(), false))); *slot.lock().unwrap() = Some(fa);
        let rec = Rec::new(ALL); a.hub.register_rpc(rec.clone());
        let (b, fb) = side(&format!("rfc-b-{copy}"), false, false).await;
        let l = link(&a, &b, true).await;
        let out = Outbox::open(None); out.hold(&format!("{l}~t"), &l, json!({"thread":"t","text":"go on","msg":"fc1"}), farsend::now_ms()).unwrap();
        let rb = Arc::new(Router::with_outbox(fb.clone(), copy, out.clone())); rb.work(&b.hub);
        for _ in 0..80 { if !copy && out.items().is_empty() { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await }
        if copy { assert!(rec.seen().is_empty(), "a copy posts no held message: {:?}", rec.seen()); assert_eq!(out.items().len(), 1, "it stays held") }
        else { assert!(out.items().is_empty(), "delivered without the switch: {:?}", out.items()); assert_eq!(rec.seen().len(), 1, "the owner took it once") }
    }
}

/// Second-machine consent enforcement + grandfathering on upgrade + structured refusal `code`:
/// 1. An existing pair paired before upgrade is grandfathered to `allow` by `grandfather_existing_pairs`
///    and keeps working with no prompt.
/// 2. A machine paired AFTER upgrade starts unset: remote tools are refused with
///    `bot.tools.not_allowed_on_machine` + `{k:"machine"}` + offered prompt (with `settings_hint_key`).
/// 3. Answering `not_now` (`skip`) keeps refusing; answering `allow_tools` (`allow`) runs the tool.
/// 4. A 403 refusal from `RpcRoutes` carries structured `code: "delivery.failed.not_allowed"` so
///    `farsend::outcome` + `rows` never rely on English word matching.
#[tokio::test]
async fn two_hub_bot_tools_consent_grandfathering_and_structured_refusal_code() {
    use crate::api::RpcHandler;
    use crate::present::fleet::prompts::{
        grandfather_existing_pairs, second_machine_prompt_now, PromptRpc,
    };

    let (old_peer, _fo) = side("bt-old", true, false).await;
    let (new_peer, _fn) = side("bt-new", true, false).await;
    let (home, _fh) = side("bt-home", false, false).await;
    let srv_old = Arc::new(Srv(Default::default()));
    let srv_new = Arc::new(Srv(Default::default()));
    old_peer.hub.set_far_mcp(srv_old.clone());
    new_peer.hub.set_far_mcp(srv_new.clone());

    // 1. Existing pair BEFORE upgrade:
    let l_old = link(&old_peer, &home, true).await;
    grandfather_existing_pairs(&home.hub).await;
    assert_eq!(home.hub.setting(&format!("bot.tools.{l_old}")).await.as_deref(), Some("allow"));
    let (ok, body) = home.hub.far_call(&l_old, "tb", "thread_launch", &json!({"prompt":"hi"})).await.unwrap();
    assert!(ok, "grandfathered pair must keep working: {body}");
    assert_eq!(srv_old.0.lock().unwrap().len(), 1);

    // 2. New machine paired AFTER upgrade onto the same home hub: unset -> refused with structured reason_code + prompt!
    know(&new_peer, &home);
    know(&home, &new_peer);
    let l_new = link_by_code(&home, &new_peer).await;
    let l_new_c = l_new.clone();
    home.hub.mirrors().set_names(Arc::new(move || vec![(l_new_c.clone(), "Lab Bench".into())]));
    assert!(second_machine_prompt_now(&home.hub, "Bub", "Desktop").await.is_some());

    let (ok, body) = home.hub.far_call(&l_new, "tb", "thread_launch", &json!({"prompt":"hi"})).await.unwrap();
    assert!(!ok, "newly paired machine must be refused until allowed");
    assert_eq!(body["reason_code"], "bot.tools.not_allowed_on_machine");
    assert_eq!(body["label_key"], "bot.tools.not.allowed.on.machine");
    assert_eq!(body["args"][0]["k"], "machine");
    assert_eq!(body["prompt"]["label_key"], "prompt.second.machine");
    assert_eq!(body["prompt"]["settings_hint_key"], "prompt.second.machine.settings.hint");
    assert!(srv_new.0.lock().unwrap().is_empty(), "refused tool must never reach remote hub");

    // 3a. Person presses "Not now" (`skip`): still refused!
    let who = crate::api::Caller { gen: "1".into(), client: 1 };
    let prpc = PromptRpc;
    let r_skip = prpc
        .call(&home.hub, &who, &json!(1), "prompt.second_machine.act", &json!({"mid": l_new, "action": "not_now"}))
        .await;
    assert_eq!(r_skip[0]["ok"], true);
    let (ok, body) = home.hub.far_call(&l_new, "tb", "thread_launch", &json!({"prompt":"hi"})).await.unwrap();
    assert!(!ok && body["reason_code"] == "bot.tools.not_allowed_on_machine");
    assert!(srv_new.0.lock().unwrap().is_empty());

    // 3b. Person later allows tools (`allow_tools` in Settings > Machines): now runs!
    let r_allow = prpc
        .call(&home.hub, &who, &json!(2), "prompt.second_machine.act", &json!({"mid": l_new, "action": "allow_tools"}))
        .await;
    assert_eq!(r_allow[0]["ok"], true);
    let (ok, body) = home.hub.far_call(&l_new, "tb", "thread_launch", &json!({"prompt":"build"})).await.unwrap();
    assert!(ok, "allowed machine must run tool: {body}");
    assert_eq!(srv_new.0.lock().unwrap().len(), 1);

    // 4. Refusing hub emits structured `code: "delivery.failed.not_allowed"` -> farsend::outcome uses it!
    let r_refused = signed(&home, &new_peer, &l_new, json!({"id":0,"m":"mcp.call","p":{"tool":"secret_run","from":"tb","args":{}}})).await;
    assert_eq!(r_refused.code, 403);
    let held = farsend::Held {
        msg: "m1".into(),
        thread: format!("{l_new}~t"),
        link: l_new.clone(),
        p: json!({"text": "hi", "msg": "m1"}),
        since: 100,
        next: 100,
        tries: 0,
        state: String::new(),
        why: String::new(),
        fail_code: String::new(),
        m: "turn.start".into(),
    };
    let after = farsend::outcome(&held, r_refused.code, &r_refused.body, 200).unwrap();
    assert_eq!(after.fail_code, "delivery.failed.not_allowed");
    let rows = farsend::rows_with_names(&[after], &format!("{l_new}~t"), 200, &|_| "Lab Bench".into());
    assert_eq!(rows[0]["delivery"]["label_key"], "delivery.failed.not.allowed");
    assert_eq!(rows[0]["delivery"]["reason_code"], "delivery.failed.not_allowed");
}

/// A terminal that keeps what was typed. Every other request takes it 40 ms; it refuses one that has the byte `!` in it, and one with `~` it answers late.
struct Shell(Mutex<Vec<Vec<u8>>>, std::sync::atomic::AtomicU64);
impl RpcHandler for Shell {
    fn methods(&self) -> &'static [&'static str] { &["term.input"] }
    fn call<'a>(&'a self, _h: &'a Arc<Hub>, _w: &'a Caller, id: &'a Value, _m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let b: Vec<u8> = p["b"].as_array().unwrap().iter().map(|x| x.as_u64().unwrap() as u8).collect();
            if self.1.fetch_add(1, Relaxed) % 2 == 0 { tokio::time::sleep(std::time::Duration::from_millis(40)).await }
            let late = b.contains(&b'~');
            if b.contains(&b'!') { return vec![json!({"t":"reply","id":id,"ok":false,"error":"gone"})] }
            self.0.lock().unwrap().push(b);
            if late { tokio::time::sleep(std::time::Duration::from_millis(600)).await }
            vec![json!({"t":"reply","id":id,"ok":true})]
        })
    }
}
/// What the asker knows of the owner: numbers or not, and the road. `cut`: the socket is cut that long after the last key.
#[derive(Clone, Copy)]
struct How { socket: bool, numbered: bool, cut: Option<u64> }
/// Types each of `keys` as a request of its own, without waiting, and gives what the terminal got and the replies by request.
async fn type_all(tag: &str, keys: &[Vec<u8>], how: How) -> (Vec<Vec<u8>>, Vec<Value>) {
    use super::super::{peerver, peerws};
    let (a, fa) = side(&format!("{tag}a"), true, false).await; let (b, fb) = side(&format!("{tag}b"), false, false).await;
    let shell = Arc::new(Shell(Default::default(), Default::default())); a.hub.register_rpc(shell.clone());
    let l = link(&a, &b, true).await;
    if how.socket {
        peerws::start(&a.hub, fa.clone()); peerws::start(&b.hub, fb.clone());
        let li = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let u = format!("http://{}", li.local_addr().unwrap());
        let h = a.hub.clone(); tokio::spawn(async move { while let Ok((s, _)) = li.accept().await { let h = h.clone(); tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; }); } });
        let (h, to) = (b.hub.clone(), l.clone()); tokio::spawn(async move { let _ = peerws::connect_outbound(h, fb, to, u).await; });
        for _ in 0..400 { if peerver::has_feature(&b.home, &l, peerver::TYPED) { break } tokio::time::sleep(std::time::Duration::from_millis(25)).await }
        assert!(peerws::connected(&b.home, &l) && peerver::has_feature(&b.home, &l, peerver::TYPED), "the owner says it on the socket");
    }
    peerver::record(&b.home, &l, "1.0.0", "x", peerver::PEER_FEATURES.iter().filter(|f| how.numbered || !matches!(**f, peerver::TYPED | peerver::ONCE)).map(|f| f.to_string()).collect());
    let client = b.hub.fresh_client(); let mut ob = b.hub.attach(client);
    let mut c = Conn { local_view_socket: false, sent: vec![], client, gen: "t".into(), view_id: String::new(), target: Value::Null, cbor: false, lastrev: 0 };
    let mut got = vec![Value::Null; keys.len()]; let mut left = keys.len();
    for (i, k) in keys.iter().enumerate() {
        for v in b.hub.request(&mut c, &json!({"id": i, "m": "term.input", "p": {"thread": format!("{l}~t"), "b": k}})).await { got[i] = v; left -= 1 }
    }
    if let Some(ms) = how.cut { tokio::time::sleep(std::time::Duration::from_millis(ms)).await; peerws::disconnect(&b.home, &l); }
    while left > 0 {
        let Ok(Some(o)) = tokio::time::timeout(std::time::Duration::from_secs(40), ob.recv()).await else { panic!("{left} without a reply") };
        if let crate::hub::Out::Value(v) = o { if v["t"] == "reply" { let i = v["id"].as_u64().unwrap() as usize; assert!(got[i].is_null(), "one reply each"); got[i] = v; left -= 1 } }
    }
    let seen = shell.0.lock().unwrap().clone(); (seen, got)
}
fn text(keys: &[&str]) -> Vec<Vec<u8>> { keys.iter().map(|s| s.as_bytes().to_vec()).collect() }
/// On main 8 requests of a window could wait; the ninth key typed meanwhile was refused and lost.
#[tokio::test] async fn far_text_typed_faster_than_the_road_arrives_whole_and_in_order() {
    let mut keys: Vec<Vec<u8>> = (0..200).map(|i| format!("{i};").into_bytes()).collect();
    keys.extend((0..100u32 << 10).map(|i| (i % 251) as u8 | 0x40).collect::<Vec<u8>>().chunks(64 << 10).map(<[u8]>::to_vec)); // a paste as the window sends it
    keys.extend((0..20).map(|i| format!("after {i};").into_bytes()));
    keys.push(vec![3]);
    for (tag, socket, numbered) in [("ra9", false, false), ("rs9", true, false), ("rt9", false, true), ("ru9", true, true)] {
        let (seen, got) = type_all(tag, &keys, How { socket, numbered, cut: None }).await;
        assert!(got.iter().all(|r| r["ok"] == true), "{tag} {:?}", got.iter().find(|r| r["ok"] != true));
        // (an owner without numbers runs the requests of a socket side by side, as before: there only the bytes are held to)
        let (mut a, mut b) = (seen.concat(), keys.concat());
        if socket && !numbered { a.sort(); b.sort() }
        assert!(a == b, "{tag}: every byte once and in order, Ctrl-C last");
        assert!(seen.len() <= 40, "{tag}: {} requests for {} keys", seen.len(), keys.len());
    }
}
#[tokio::test] async fn far_text_behind_a_request_that_failed_is_refused_not_sent_with_a_hole() {
    for (tag, socket, numbered) in [("rb9", false, false), ("rd9", true, true)] {
        let (seen, got) = type_all(tag, &text(&["r", "!", "m", " ", "x", "\n"]), How { socket, numbered, cut: None }).await;
        assert_eq!(got[0]["ok"], true);
        assert!(got[1..].iter().all(|r| r["ok"] == false && r["error"] == "gone"), "{got:?}");
        assert_eq!(seen.concat(), b"r", "{tag}: nothing of what came after");
    }
}
/// The socket closed before the answer came: the same request went again over HTTP, and the text was typed twice.
#[tokio::test] async fn far_text_whose_answer_was_lost_with_the_socket_is_typed_once() {
    let keys = text(&["l", "s~", " ", "-", "a", "\n"]);
    let (seen, got) = type_all("rc9", &keys, How { socket: true, numbered: true, cut: Some(200) }).await;
    assert!(got.iter().all(|r| r["ok"] == true), "{got:?}");
    assert_eq!(seen.concat(), keys.concat(), "all of it, once");
}
#[tokio::test] async fn an_owner_without_numbers_is_sent_nothing_twice_and_the_person_is_told() {
    let (seen, got) = type_all("re9", &text(&["l", "s~"]), How { socket: true, numbered: false, cut: Some(200) }).await;
    tokio::time::sleep(std::time::Duration::from_millis(900)).await;
    assert_eq!(seen.concat().iter().filter(|b| **b == b'~').count(), 1);
    assert!(got[1]["error"].as_str().is_some_and(|e| e.contains("may not have arrived")), "{got:?}");
}
#[tokio::test] async fn numbered_text_is_done_once_and_in_order_whatever_comes_first() {
    use super::super::fartype::once;
    let done = Arc::new(Mutex::new(vec![]));
    let act = |n: u64, ok: bool| { let d = done.clone(); async move { d.lock().unwrap().push(n); json!({"t":"reply","ok":ok,"error":"gone"}) } };
    let r = tokio::join!(once("l", "r", 2, act(2, true)), once("l", "r", 0, act(0, true)), once("l", "r", 1, act(1, true)), once("l", "r", 1, act(1, true)));
    assert!([&r.0, &r.1, &r.2, &r.3].iter().all(|r| r["ok"] == true), "{r:?}");
    assert_eq!(*done.lock().unwrap(), [0, 1, 2]);
    let r = tokio::join!(once("l", "r", 4, act(4, true)), once("l", "r", 3, act(3, false)));
    assert_eq!((&r.0["error"], &r.1["error"]), (&json!("gone"), &json!("gone")), "what is behind a failure is not done");
    assert_eq!(*done.lock().unwrap(), [0, 1, 2, 3]);
}
#[tokio::test(start_paused = true)] async fn text_whose_predecessor_never_comes_is_asked_for_again() {
    use super::super::fartype::once;
    assert_eq!(once("l", "s", 1, async { panic!("not its turn") }).await["want"], 0);
}

/// Takes its time, and counts.
struct Slow(std::sync::atomic::AtomicUsize);
impl RpcHandler for Slow {
    fn methods(&self) -> &'static [&'static str] { &["thread.fork"] }
    fn call<'a>(&'a self, _h: &'a Arc<Hub>, _w: &'a Caller, id: &'a Value, _m: &'a str, _p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move { let n = self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1; tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            vec![json!({"t":"reply","id":id,"ok":true,"thread":format!("t-new-{n}")})] })
    }
}
/// The owner is slow, and the asking hub sends the same bytes again before the answer (over the other road): one thread, and both get its answer.
#[tokio::test] async fn far_a_change_sent_twice_while_the_owner_is_slow_runs_once() {
    let (a, _fa) = side("once-a", true, false).await; let (b, _fb) = side("once-b", false, false).await; let l = link(&a, &b, true).await;
    let slow = Arc::new(Slow(Default::default())); a.hub.register_rpc(slow.clone());
    let body: Value = serde_json::from_str(&nonced(r#"{"id":0,"m":"thread.fork","p":{"thread":"t"}}"#)).unwrap();
    // (a second apart: the same bytes signed in the same second are a replay)
    let again = async { tokio::time::sleep(std::time::Duration::from_millis(1100)).await; signed(&b, &a, &l, body.clone()).await };
    let (x, y) = tokio::join!(signed(&b, &a, &l, body.clone()), again);
    assert_eq!((x.code, y.code), (200, 200), "{} {}", x.body, y.body);
    assert_eq!(slow.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(x.body.contains("t-new-1") && x.body == y.body, "{} {}", x.body, y.body);
}
/// The second try of a new thread there is the same request, by its number: the owner may have made it and only the answer was lost.
#[tokio::test] async fn far_a_new_thread_asked_again_keeps_its_number() {
    let (a, _fa) = side("num-a", true, false).await; let (b, _fb) = side("num-b", false, false).await; let l = link(&a, &b, true).await;
    // the owner's address becomes one that takes a request and hangs up without an answer
    let door = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let at = format!("http://127.0.0.1:{}", door.local_addr().unwrap().port());
    let bodies: Arc<Mutex<Vec<Value>>> = Default::default(); let got = bodies.clone();
    tokio::spawn(async move { loop {
        use tokio::io::AsyncReadExt;
        let Ok((mut s, _)) = door.accept().await else { return }; let mut buf = vec![]; let mut chunk = [0u8; 4096];
        let v = loop {
            if let Some(v) = buf.windows(4).position(|w| w == b"\r\n\r\n").and_then(|i| serde_json::from_slice::<Value>(&buf[i + 4..]).ok()) { break v }
            match s.read(&mut chunk).await { Ok(n) if n > 0 => buf.extend_from_slice(&chunk[..n]), _ => break Value::Null }
        };
        if v["m"] == "thread.create" { got.lock().unwrap().push(v) }
    } });
    let name = b.p.table.with(|p| p.peer(&l).unwrap().name.clone());
    b.p.routes.machines(json!({"self":{"name":"b","url":url(&b),"domain":""},"peers":[{"name":name,"url":at,"version":"1","named":true}]}), vec![]);
    b.hub.commit(&json!({"$":"PeerSet","id":l,"name":name,"url":at,"revoked":false,"at":9})).await.unwrap(); settle().await;
    let r = ask(&b, 7, "thread.create", json!({"project": format!("{l}~p"), "title": "New thread"})).await;
    assert_eq!(r["error"], "that machine is away");
    // the same for an agent's tool, in exactly these words: by them its message or launch is held and goes later (agents/far.rs)
    assert_eq!(b.hub.far_call(&l, "t9", "thread_launch", &json!({"prompt": "x"})).await.unwrap_err(), "that machine is away");
    let g = bodies.lock().unwrap(); assert_eq!(g.len(), 2, "{g:?}");
    assert!(g[0]["n"].as_str().is_some_and(|n| !n.is_empty())); assert_eq!(g[0], g[1]);
}
/// The owner is killed after it made the thread and before its answer left, and is asked again once it is back: one thread, twenty times of twenty.
#[tokio::test(flavor = "multi_thread")] async fn far_a_new_thread_is_made_once_though_its_owner_was_killed() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (a, _fa) = side("once-a", true, false).await; let (b, _fb) = side("once-b", false, false).await; let l = link(&a, &b, true).await;
    let dir = crate::plat::tmp::dir("rpc-made-once"); let root = dir.to_path_buf();
    const SEED: &str = concat!(r#"{"$":"ProjectCreated","id":"p1","title":"p","root":"/work/p","at":1}"#, "\n", r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"One","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}"#, "\n");
    // the owner of one request, started on what the log holds: its answer
    async fn owner(home: &std::path::Path, log: &str, body: &Value) -> Value {
        std::fs::create_dir_all(home).unwrap(); std::fs::write(home.join("events.jsonl"), log).unwrap(); std::fs::write(home.join("token"), "tok").unwrap();
        let h = Hub::start(crate::hub::Cfg { home: home.into(), version: "1".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        crate::commands::start(h.clone()); let (mut c, _) = h.connect(true); h.request(&mut c, body).await.remove(0)
    }
    let door = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let at = format!("http://127.0.0.1:{}", door.local_addr().unwrap().port()); let homes = root.clone();
    tokio::spawn(async move { loop {
        let Ok((mut s, _)) = door.accept().await else { return }; let homes = homes.clone();
        tokio::spawn(async move {
            let mut buf = vec![]; let mut chunk = [0u8; 4096];
            let v = loop {
                if let Some(v) = buf.windows(4).position(|w| w == b"\r\n\r\n").and_then(|i| serde_json::from_slice::<Value>(&buf[i + 4..]).ok()) { break v }
                match s.read(&mut chunk).await { Ok(n) if n > 0 => buf.extend_from_slice(&chunk[..n]), _ => return }
            };
            if v["m"] != "thread.create" { return }
            let (first, second) = (homes.join(format!("{}-1", v["p"]["title"].as_str().unwrap())), homes.join(format!("{}-2", v["p"]["title"].as_str().unwrap())));
            if !first.exists() { assert_eq!(owner(&first, SEED, &v).await["ok"], true); return } // (made, and it dies: no answer)
            let r = owner(&second, &std::fs::read_to_string(first.join("events.jsonl")).unwrap(), &v).await.to_string();
            let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{r}", r.len()).as_bytes()).await;
        });
    } });
    let name = b.p.table.with(|p| p.peer(&l).unwrap().name.clone());
    b.p.routes.machines(json!({"self":{"name":"b","url":url(&b),"domain":""},"peers":[{"name":name,"url":at,"version":"1","named":true}]}), vec![]);
    b.hub.commit(&json!({"$":"PeerSet","id":l,"name":name,"url":at,"revoked":false,"at":9})).await.unwrap(); settle().await;
    let (b, l, root) = (&b, &l, &root);
    let made = futures_util::future::join_all((0..20u64).map(|i| async move {
        let mut p = json!({"project": format!("{l}~p1"), "title": format!("N{i}"), "env": "local"}); if i % 2 == 1 { p["parent"] = json!(format!("{l}~t1")) }
        let r = ask(b, 100 + i, "thread.create", p).await; assert_eq!(r["ok"], true, "{r}");
        let log = std::fs::read_to_string(root.join(format!("N{i}-2/events.jsonl"))).unwrap();
        let ids: Vec<String> = log.lines().filter_map(|x| serde_json::from_str::<Value>(x).ok()).filter(|e| e["$"] == "ThreadCreated" && e["id"] != "t1").map(|e| format!("{l}~{}", e["id"].as_str().unwrap())).collect();
        assert!(ids.contains(&r["thread"].as_str().unwrap().to_string()), "the answer names it: {r} {ids:?}"); ids.len()
    })).await;
    assert_eq!(made, vec![1; 20], "threads made for each request");
}
/// The asker `b` with a socket to the owner through a line that can go silent (`dead`): what is written into it stays there, also that one end hung up,
/// and comes when the line is good again. The owner's address for plain HTTP stays good; it takes sockets at `owner`.
struct Line { a: Node, b: Node, fb: Arc<FarSync>, l: String, slow: Arc<Slow>, dead: Arc<std::sync::atomic::AtomicBool>, owner: String }
/// `once`: the owner says it runs a request that comes twice once.
async fn through_a_line(tag: &str, once: bool) -> Line {
    use super::super::{peerver, peerws};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (a, fa) = side(&format!("{tag}a"), true, false).await; let (b, fb) = side(&format!("{tag}b"), false, false).await;
    let slow = Arc::new(Slow(Default::default())); a.hub.register_rpc(slow.clone());
    let l = link(&a, &b, true).await;
    peerws::start(&a.hub, fa);
    let owner = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let at = owner.local_addr().unwrap();
    let h = a.hub.clone(); tokio::spawn(async move { while let Ok((s, _)) = owner.accept().await { let h = h.clone(); tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; }); } });
    let dead = Arc::new(std::sync::atomic::AtomicBool::new(false)); let d = dead.clone();
    let line = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let u = format!("http://{}", line.local_addr().unwrap());
    tokio::spawn(async move {
        let (near, _) = line.accept().await.unwrap(); let far = tokio::net::TcpStream::connect(at).await.unwrap();
        let ((nr, nw), (fr, fw)) = (near.into_split(), far.into_split());
        let carry = |mut r: tokio::net::tcp::OwnedReadHalf, mut w: tokio::net::tcp::OwnedWriteHalf| { let d = d.clone(); async move {
            let mut buf = vec![0; 16 << 10];
            loop {
                let n = r.read(&mut buf).await.unwrap_or(0);
                while d.load(Relaxed) { tokio::time::sleep(std::time::Duration::from_millis(20)).await }
                if n == 0 || w.write_all(&buf[..n]).await.is_err() { break }
            }
        } };
        tokio::join!(carry(nr, fw), carry(fr, nw));
    });
    let (h, f, to) = (b.hub.clone(), fb.clone(), l.clone()); tokio::spawn(async move { let _ = peerws::connect_outbound(h, f, to, u).await; });
    for _ in 0..400 { if peerver::has_feature(&b.home, &l, peerver::ONCE) { break } tokio::time::sleep(std::time::Duration::from_millis(25)).await }
    assert!(peerws::connected(&b.home, &l) && peerver::has_feature(&b.home, &l, peerver::ONCE), "the owner says it on the socket");
    peerver::record(&b.home, &l, "1.0.0", "x", peerver::PEER_FEATURES.iter().filter(|f| once || **f != peerver::ONCE).map(|f| f.to_string()).collect());
    Line { a, b, fb, l, slow, dead, owner: format!("http://{at}") }
}
const FORK: &str = r#"{"id":0,"m":"thread.fork","p":{"thread":"t"}}"#;
/// On main it waited the 20 s of a request on that socket, and only then took the other road.
#[tokio::test] async fn far_a_request_on_a_dead_line_goes_over_the_other_road_and_runs_once() {
    let Line { a: _a, b, fb, l, slow, dead, .. } = through_a_line("dl", true).await;
    dead.store(true, Relaxed);
    let r = tokio::time::timeout(std::time::Duration::from_secs(14), post(&fb, &b.hub, &l, FORK)).await.expect("the line is found dead");
    assert!(r.0 == 200 && r.1.contains("t-new-1"), "{r:?}");
    assert_eq!(slow.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    // the next one does not wait for the line at all; the first copy comes when it is good again, and does not run
    assert!(!crate::net::peerws::connected(&b.home, &l) && crate::net::peerws::open(&b.home, &l));
    assert_eq!(crate::net::peerws::call_once(&b.home, &l, "/far/rpc", FORK).await, None);
    dead.store(false, Relaxed);
    for _ in 0..400 { if crate::net::peerws::connected(&b.home, &l) { break } tokio::time::sleep(std::time::Duration::from_millis(25)).await }
    assert_eq!(post(&fb, &b.hub, &l, r#"{"id":0,"m":"home.ping","p":{}}"#).await.0 != 0, true);
    assert!(crate::net::peerws::connected(&b.home, &l), "a byte took the doubt back"); assert_eq!(slow.0.load(std::sync::atomic::Ordering::SeqCst), 1);
}
/// One key for an owner that runs it once takes the other road too, under its number.
#[tokio::test] async fn far_what_is_asked_only_once_takes_the_other_road_of_a_dead_line_when_the_owner_runs_it_once() {
    let Line { a: _a, b, fb, l, slow, dead, .. } = through_a_line("d1", true).await;
    dead.store(true, Relaxed);
    let r = tokio::time::timeout(std::time::Duration::from_secs(14), post_once(&fb, &b.hub, &l, FORK)).await.expect("the line is found dead");
    assert!(r.0 == 200 && r.1.contains("t-new-1"), "{r:?}"); assert_eq!(slow.0.load(std::sync::atomic::Ordering::SeqCst), 1);
}
#[tokio::test] async fn far_a_push_on_a_dead_line_is_told_at_once() {
    let Line { a: _a, b, fb: _fb, l, dead, .. } = through_a_line("dp", true).await;
    dead.store(true, Relaxed);
    let push = crate::net::farprefetch::push_delta(&b.home, &l, "E", 0, 1, &[], std::time::Duration::from_secs(60));
    assert_eq!(tokio::time::timeout(std::time::Duration::from_secs(14), push).await.expect("the line is found dead"), None);
}
/// A program runs in a terminal on the owner while the line is silent for some seconds and a request waits: it goes on, takes keys and shows its text.
/// `Anew`: the line stays dead and a new socket takes its place; what the program printed into the old one is shown again.
/// `Cut`: the socket ends on both sides and the owner cannot be asked at all until a new one stands. `Over`: the same, and the owner has the terminal no more.
#[derive(Clone, Copy, PartialEq)]
enum Fate { Hole, Anew, Cut, Over }
/// The program of these tests: it counts the lines it gets. Its first line is typed only when it says "ready": the end of a line that arrives while
/// the shell is starting a program can be lost, in any terminal.
const COUNTS: &str = r#"n=0; echo rea""dy; while read x; do n=$((n+1)); echo "got $n $x"; done"#;
async fn a_terminal_over_a_hole(tag: &str, fate: Fate) {
    use crate::{hub::Out, net::peerws}; let secs = std::time::Duration::from_secs;
    let Line { a, b, fb, l, dead, owner, .. } = through_a_line(tag, true).await;
    crate::term::start(a.hub.clone());
    let client = b.hub.fresh_client(); let mut ob = b.hub.attach(client);
    let seen: Arc<Mutex<Vec<Value>>> = Default::default(); let keep = seen.clone();
    tokio::spawn(async move { while let Some(o) = ob.recv().await { if let Out::Value(v) = o { keep.lock().unwrap().push(v) } } });
    let mut c = Conn { local_view_socket: false, sent: vec![], client, gen: "t".into(), view_id: String::new(), target: Value::Null, cbor: false, lastrev: 0 };
    let (mut id, s2, hub) = (0, seen.clone(), b.hub.clone());
    let mut ask = async |m: &str, p: Value| -> Value {
        id += 1; let r = hub.request(&mut c, &json!({"id": id, "m": m, "p": p})).await;
        for _ in 0..800 {
            if let Some(v) = r.iter().chain(s2.lock().unwrap().iter()).find(|v| v["t"] == "reply" && v["id"] == json!(id)) { return v.clone() }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await
        }
        panic!("no answer to {m}")
    };
    let shows = async |what: &str| { for _ in 0..400 {
        let text: Vec<u8> = seen.lock().unwrap().iter().filter(|v| v["t"] == "term").flat_map(crate::term::frame::output).collect();
        if String::from_utf8_lossy(&text).contains(what) { return true } tokio::time::sleep(std::time::Duration::from_millis(25)).await
    } false };
    let r = ask("machine.term.new", json!({"on": l, "cols": 80, "rows": 24})).await;
    let key = r["result"]["key"].as_str().unwrap_or_else(|| panic!("{r}")).to_string();
    let r = ask("machine.term.write", json!({"thread": key, "text": format!("{COUNTS}\n")})).await; assert_eq!(r["ok"], true, "{r}");
    assert!(shows("ready").await);
    ask("machine.term.write", json!({"thread": key, "text": "one\n"})).await;
    assert!(shows("got 1 one").await, "the terminal shows {:?}", String::from_utf8_lossy(&seen.lock().unwrap().iter().filter(|v| v["t"] == "term").flat_map(crate::term::frame::output).collect::<Vec<u8>>()));

    let said = async |state: &str| { for _ in 0..400 {
        if seen.lock().unwrap().iter().rev().find(|v| v["t"] == "term" && v["state"].is_string()).is_some_and(|v| v["state"] == state) { return true }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await
    } false };
    if matches!(fate, Fate::Cut | Fate::Over) {
        // plain HTTP goes nowhere either
        let name = b.p.table.with(|p| p.peer(&l).unwrap().name.clone()); let nowhere = "http://127.0.0.1:9";
        b.p.routes.machines(json!({"self":{"name":"b","url":url(&b),"domain":""},"peers":[{"name":name,"url":nowhere,"version":"1","named":true}]}), vec![]);
        b.hub.commit(&json!({"$":"PeerSet","id":l,"name":name,"url":nowhere,"revoked":false,"at":9})).await.unwrap(); settle().await;
        peerws::disconnect(&b.home, &l);
        for _ in 0..400 { if !peerws::open(&a.home, &l) && !peerws::open(&b.home, &l) { break } tokio::time::sleep(std::time::Duration::from_millis(25)).await }
        assert!(!peerws::open(&a.home, &l), "the owner has seen it end too");
        assert!(said("lost").await, "the window is told");
        let r = ask("machine.term.write", json!({"thread": key, "text": "gone\n"})).await; assert_eq!((r["ok"].clone(), r["error"].as_str()), (json!(false), Some(crate::net::kept::GONE)));
        if fate == Fate::Over { let t = crate::term::get(&a.hub).unwrap(); for _ in 0..crate::term::KEPT { t.age().await } }
        let (h, f, to) = (b.hub.clone(), fb.clone(), l.clone()); tokio::spawn(async move { let _ = peerws::connect_outbound(h, f, to, owner).await; });
        if fate == Fate::Over { assert!(said("stopped").await, "closed, not kept"); return }
        assert!(said("running").await, "it is there again");
        let r = ask("machine.term.write", json!({"thread": key, "text": "two\n"})).await; assert_eq!(r["ok"], true, "{r}");
        assert!(shows("got 2 two").await, "the same program goes on, and the key pressed meanwhile was not typed");
        ask("machine.term.stop", json!({"thread": key})).await;
        return
    }
    dead.store(true, Relaxed); let began = std::time::Instant::now();
    tokio::time::timeout(secs(14), post(&fb, &b.hub, &l, r#"{"id":0,"m":"home.ping","p":{}}"#)).await.expect("the line is found dead");
    let r = ask("machine.term.write", json!({"thread": key, "text": "mid\n"})).await; assert_eq!(r["ok"], true, "a key in the hole: {r}");
    if fate == Fate::Anew {
        let (h, f, to) = (b.hub.clone(), fb.clone(), l.clone()); tokio::spawn(async move { let _ = peerws::connect_outbound(h, f, to, owner).await; });
        for _ in 0..400 { if peerws::connected(&b.home, &l) { break } tokio::time::sleep(std::time::Duration::from_millis(25)).await }
        assert!(peerws::connected(&b.home, &l), "a new socket is there");
    } else { tokio::time::sleep(secs(6).saturating_sub(began.elapsed())).await; dead.store(false, Relaxed); }
    assert!(shows("got 2 mid").await, "what was printed in the hole");
    let r = ask("machine.term.write", json!({"thread": key, "text": "two\n"})).await; assert_eq!(r["ok"], true, "{r}");
    assert!(shows("got 3 two").await, "the same program goes on");
    ask("machine.term.stop", json!({"thread": key})).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn far_a_terminal_lives_through_a_hole_on_the_dead_line() { a_terminal_over_a_hole("dh", Fate::Hole).await }
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn far_a_terminal_moves_from_the_dead_line_to_a_new_socket() { a_terminal_over_a_hole("dm", Fate::Anew).await }
/// On main the program was ended with the socket, also when a new one stood half a second later.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn far_a_kept_terminal_lives_through_a_cut() { a_terminal_over_a_hole("dc", Fate::Cut).await }
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn far_a_kept_terminal_that_is_over_is_said_to_be_closed() { a_terminal_over_a_hole("de", Fate::Over).await }
/// A phone and the web page send each key as a request of its own. On main each got a task of its own as well, and a quick "echo" was typed there as "ecoh".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn far_keys_from_a_phone_or_the_web_are_typed_in_the_order_they_came() {
    use futures_util::{SinkExt, StreamExt}; use tokio_tungstenite::tungstenite::Message;
    let Line { a, b, l, dead, .. } = through_a_line("do2", true).await; crate::term::start(a.hub.clone());
    let (near, far) = tokio::io::duplex(1 << 20);
    let (h, token) = (b.hub.clone(), std::fs::read_to_string(b.home.join("token")).unwrap().trim().to_string());
    tokio::spawn(async move { crate::data::socket_with(h, far, true, crate::data::Principal::Native(token), "x".into()).await });
    let (mut tx, mut rx) = tokio_tungstenite::client_async("ws://x/ws?data=1&enc=json", near).await.unwrap().0.split();
    let got: Arc<Mutex<Vec<Value>>> = Default::default(); let keep = got.clone();
    tokio::spawn(async move { while let Some(Ok(m)) = rx.next().await { if let Message::Text(t) = m { keep.lock().unwrap().push(serde_json::from_str(&t).unwrap()) } } });
    let mut say = async |id: u64, m: &str, p: Value| tx.send(Message::Text(json!({"id": id, "m": m, "p": p}).to_string().into())).await.unwrap();
    let reply = async |id: u64| { for _ in 0..800 {
        if let Some(v) = got.lock().unwrap().iter().find(|v| v["t"] == "reply" && v["id"] == json!(id)) { return v.clone() }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await
    } panic!("no answer to {id}") };
    let shows = async |what: &str| { use base64::Engine; for _ in 0..400 {
        let text: Vec<u8> = got.lock().unwrap().iter().filter(|v| v["k"] == "term").flat_map(|v| base64::engine::general_purpose::STANDARD.decode(v["b"].as_str().unwrap_or("")).unwrap()).collect();
        if String::from_utf8_lossy(&text).contains(what) { return true } tokio::time::sleep(std::time::Duration::from_millis(25)).await
    } false };
    say(1, "machine.term.new", json!({"on": l, "cols": 200, "rows": 24})).await; let r = reply(1).await;
    let key = r["result"]["key"].as_str().unwrap_or_else(|| panic!("{r}")).to_string();
    say(2, "term.watch", json!({"key": key})).await; let r = reply(2).await; assert_eq!(r["ok"], true, "{r}");
    say(3, "term.write", json!({"key": key, "text": format!("{COUNTS}\n")})).await; assert!(shows("ready").await);
    // the answers to the first keys come late: the line is silent for a moment
    let line: String = ('a'..='z').cycle().take(120).collect(); dead.store(true, Relaxed);
    for (i, c) in line.chars().chain(['\n']).enumerate() { say(10 + i as u64, "term.write", json!({"key": key, "text": c.to_string()})).await }
    tokio::time::sleep(std::time::Duration::from_millis(300)).await; dead.store(false, Relaxed);
    for i in 0..=line.len() as u64 { let r = reply(10 + i).await; assert_eq!((r["ok"].clone(), r["result"]["sent"].clone()), (json!(true), json!(1)), "{r}"); }
    assert!(shows(&format!("got 1 {line}")).await, "each letter in its place");
    say(4, "term.stop", json!({"key": key})).await; reply(4).await;
}
/// A phone goes to the background and comes back at once on a new connection: on main its program on the other machine had ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn far_a_kept_terminal_waits_for_a_phone_that_was_in_the_background() {
    let Line { a, b, l, .. } = through_a_line("dk", true).await; crate::term::start(a.hub.clone());
    let ask = async |client: u64, m: &str, p: Value| b.hub.far_ask(client, m, &p).await.unwrap();
    let there = |client: u64| { let mut ob = b.hub.attach(client); let text = Arc::new(Mutex::new(vec![])); let t = text.clone();
        tokio::spawn(async move { while let Some(o) = ob.recv().await { if let crate::hub::Out::Value(v) = o { if v["t"] == "term" { t.lock().unwrap().extend(crate::term::frame::output(&v)) } } } }); text };
    let shows = async |t: &Arc<Mutex<Vec<u8>>>, what: &str| { for _ in 0..400 { if String::from_utf8_lossy(&t.lock().unwrap()).contains(what) { return true } tokio::time::sleep(std::time::Duration::from_millis(25)).await } false };
    let (one, two) = (b.hub.fresh_client(), b.hub.fresh_client()); let text = there(one);
    let r = ask(one, "machine.term.new", json!({"on": l, "cols": 80, "rows": 24})).await; let key = r["result"]["key"].as_str().unwrap_or_else(|| panic!("{r}")).to_string();
    ask(one, "machine.term.write", json!({"thread": key, "text": format!("{COUNTS}\n")})).await; assert!(shows(&text, "ready").await);
    ask(one, "machine.term.write", json!({"thread": key, "text": "one\n"})).await; assert!(shows(&text, "got 1 one").await);
    b.hub.detach(one); let text = there(two);
    let r = ask(two, "machine.term.read", json!({"thread": key})).await; assert_eq!((r["ok"].clone(), r["result"]["state"].as_str()), (json!(true), Some("running")), "{r}");
    ask(two, "machine.term.write", json!({"thread": key, "text": "two\n"})).await; assert!(shows(&text, "got 2 two").await, "the same program");
    // a read that is refused enters nobody, and takes nothing from who is entered
    let nobody = b.hub.fresh_client(); let _seen = there(nobody);
    for (client, stays) in [(nobody, false), (two, true)] {
        let r = ask(client, "machine.term.read", json!({"thread": format!("{l}~rterm:7")})).await; assert_eq!(r["ok"], false, "{r}");
        assert_eq!(b.hub.far_watching(client, &l), stays);
    }
    // closed and gone at once: it ends there, whichever of the two is heard first
    let local = key.split_once('~').unwrap().1.to_string(); let running = async || { let t = crate::term::get(&a.hub).unwrap(); for _ in 0..200 { if !t.runs(&local).await { return false } tokio::time::sleep(std::time::Duration::from_millis(25)).await } true };
    assert!(crate::term::get(&a.hub).unwrap().runs(&local).await);
    b.hub.detach(two); let last = b.hub.fresh_client();
    b.hub.far_raw(&l, "viewer.drop", &json!({"sub": two, "keep": true})).await;
    b.hub.far_raw(&l, "viewer.call", &json!({"sub": last, "m": "machine.term.stop", "p": {"thread": local}})).await;
    assert!(!running().await);
}
/// An owner of an older build would run the change twice: it keeps its 20 s, and the socket is not doubted.
#[tokio::test] async fn far_a_change_for_an_older_owner_waits_on_the_dead_line_and_a_read_does_not() {
    let Line { a: _a, b, fb, l, slow, dead, .. } = through_a_line("do", false).await;
    dead.store(true, Relaxed);
    assert!(tokio::time::timeout(std::time::Duration::from_secs(9), post(&fb, &b.hub, &l, FORK)).await.is_err(), "still waiting");
    assert!(crate::net::peerws::connected(&b.home, &l)); assert_eq!(slow.0.load(std::sync::atomic::Ordering::SeqCst), 0);
    let r = tokio::time::timeout(std::time::Duration::from_secs(14), post(&fb, &b.hub, &l, r#"{"id":0,"m":"home.ping","p":{}}"#)).await.expect("the line is found dead");
    assert!(r.0 != 0, "{r:?}");
}
#[tokio::test] async fn far_router_does_not_intercept_local_project_path_with_tilde() {
    let (b, fb) = side("rtilde", false, false).await;
    let rec = Rec::new(&["mgmt.bom.edit"]);
    b.hub.register_rpc(rec.clone());
    let router = Router::with_copy(fb, false);
    for path in ["/tmp/my~board/b.kicad_pro", r"C:\Users\RUNNER~1\AppData\Local\Temp\p\b.kicad_pro"] {
        let p = json!({"project": path, "thread": "t1"});
        assert!(!router.wants("mgmt.bom.edit", &p), "router must not intercept local path: {path}");
        let r = ask(&b, 42, "mgmt.bom.edit", p).await;
        assert_eq!(r["ok"], true, "must run locally instead of far refusal: {r}");
    }
    assert_eq!(rec.seen().len(), 2, "both tilde-path requests reached local handler");
}

#[tokio::test]
async fn viewer_pull_stops_after_five_bad_replies_in_a_row() {
    use std::time::{Duration, Instant};
    let calls = Arc::new(AtomicU64::new(0));
    let seen = calls.clone();
    let extra: Extra = Arc::new(move |_, req| {
        let seen = seen.clone();
        Box::pin(async move {
            if req.route() != "/far/rpc" || !String::from_utf8_lossy(&req.body).contains("viewer.pull") { return None }
            let body = match seen.fetch_add(1, Relaxed) {
                0 | 2 | 5 => "<html>Sign in</html>",
                1 => r#"{"frames":[],"gone":false}"#, // a real empty reply resets the count
                3 | 6 => "{}",
                4 => r#"{"frames":false}"#,
                _ => r#"{"frames":[],"gone":true}"#, // bound the old loop too
            };
            Some(HttpReply::text("200 OK", body))
        })
    });
    let a = node_extra("pull-bad", false, false, Some(extra)).await;
    let (b, sync) = side("pull-here", false, false).await;
    let id = link(&a, &b, true).await;
    let client = b.hub.fresh_client();
    let _out = b.hub.attach(client);
    let router = Router::with_copy(sync.clone(), false);
    router.watching.lock().unwrap().insert(client, (id.clone(), "root".into()));
    router.pulling.lock().unwrap().insert(client);
    tokio::time::pause(); // advance the retry sleeps without waiting ten real seconds
    let start = Instant::now();
    pull_loop(sync, b.hub.clone(), router.watching.clone(), router.pulling.clone(), client, id);
    while router.pulling.lock().unwrap().contains(&client) {
        assert!(start.elapsed() < Duration::from_secs(30), "viewer still polling");
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    assert_eq!(calls.load(Relaxed), 7, "one failure, one valid reply, then five failures");
}
// ---- a hub that still starts (net/startgate.rs) ----
/// The machine is linked before its agents and bots are there. A message, a list nobody answers yet and a request about the uberbot's home that come then
/// run once, when the start is over; while it goes on they are told "not ready", which leaves nothing behind and which the sender's outbox tries again.
/// What a part that is there already answers, and a thread's move, do not wait.
#[tokio::test] async fn a_machine_that_still_starts_does_what_it_is_asked_when_its_start_is_over() {
    let (early, rec) = (Rec::new(&["thread.rename"]), Rec::new(&["turn.start", "fs.list"]));
    let (a, fa) = side("gate-owner", true, false).await; a.hub.register_rpc(early.clone());
    let (b, _) = side("gate-asks", false, false).await; let l = link(&b, &a, true).await;
    let turn = |msg: &str| json!({"n": format!("n-{msg}"), "id": 0, "m": "turn.start", "p": {"thread": "t", "msg": msg, "text": "hello"}}).to_string();
    let send = async |body: String| serve_authenticated(false, &fa, &a.hub, &l, body.as_bytes()).await;
    let home = json!({"n": "h1", "id": 0, "m": "home.state", "p": {}}).to_string(); let ping = json!({"n": "h2", "id": 0, "m": "home.ping", "p": {}}).to_string();
    let start = a.hub.start_gate.close();
    let read = json!({"n": "r1", "id": 0, "m": "fs.list", "p": {"thread": "t"}}).to_string();
    let rename = json!({"n": "r2", "id": 0, "m": "thread.rename", "p": {"thread": "t", "id": "t", "title": "x"}}).to_string();
    let mv = json!({"n": "r3", "id": 0, "m": "home.thread_pull", "p": {}}).to_string();
    let n0 = a.hub.store.len(); let t0 = std::time::Instant::now();
    assert_eq!((send(rename).await.status, early.seen().len()), ("200 OK", 1), "a part that is there answers");
    assert_eq!((send(ping).await.status, send(mv).await.status), ("200 OK", "200 OK"), "and whether it is there, and a move");
    assert!(t0.elapsed() < std::time::Duration::from_secs(8), "none of them waited");
    let (t, h, l1) = tokio::join!(send(turn("m1")), send(home.clone()), send(read.clone()));
    assert!([&t, &h, &l1].iter().all(|r| is_not_ready(r)), "{} {} {}", t.status, h.status, l1.status); assert!(unavailable(503) && a.hub.store.len() == n0, "nothing was kept of the message");
    // the same request again, under the same number, while the start comes to its end
    let (t, h, l1, _) = tokio::join!(send(turn("m1")), send(home), send(read), async { tokio::time::sleep(std::time::Duration::from_millis(300)).await; a.hub.register_rpc(rec.clone()); assert_eq!(rec.seen().len(), 0); drop(start) });
    assert_eq!((t.status, h.status, l1.status), ("200 OK", "200 OK", "200 OK")); assert_eq!(rec.seen().iter().filter(|(m, _)| m == "turn.start").count(), 1, "once");
    assert_eq!(send(turn("m1")).await.status, "200 OK"); assert_eq!(rec.seen().iter().filter(|(m, _)| m == "turn.start").count(), 1, "and never twice");
}

/// A hub that ends has closed its agents. A person's message from another machine is then "not ready" and stays with its sender, whether it comes after that
/// or was under way; only that case changes: a thread that is busy or full says so as before, and so does an ending hub of anything that is no message.
#[tokio::test] async fn a_machine_that_ends_leaves_a_message_with_its_sender() {
    struct Says(Mutex<&'static str>, std::sync::atomic::AtomicUsize);
    impl RpcHandler for Says {
        fn methods(&self) -> &'static [&'static str] { &["turn.start", "thread.rename"] }
        fn call<'a>(&'a self, h: &'a Arc<Hub>, _w: &'a Caller, id: &'a Value, _m: &'a str, _p: &'a Value) -> Fut<'a, Vec<Value>> { Box::pin(async move {
            self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst); let e = *self.0.lock().unwrap(); if e == "ends" { h.start_gate.end(); return vec![json!({"t":"reply","id":id,"ok":false,"error":crate::agents::UNSURE})] }
            vec![json!({"t":"reply","id":id,"ok":false,"error":e})] }) }
    }
    let says = Arc::new(Says(Mutex::new(""), Default::default())); let ran = || says.1.load(std::sync::atomic::Ordering::SeqCst);
    let (a, fa) = side("end-owner", true, false).await; a.hub.register_rpc(says.clone());
    let (b, _) = side("end-asks", false, false).await; let l = link(&b, &a, true).await;
    let send = async |n: &str, m: &str| serve_authenticated(false, &fa, &a.hub, &l, json!({"n": n, "id": 0, "m": m, "p": {"thread": "t", "id": "t", "title": "x", "msg": n, "text": "hello"}}).to_string().as_bytes()).await;
    let held = || farsend::Held { msg: "m".into(), thread: "t".into(), link: l.clone(), p: json!({}), since: 0, next: 0, tries: 0, state: String::new(), why: String::new(), fail_code: String::new(), m: "turn.start".into() };
    let after = |r: &HttpReply| farsend::outcome(&held(), r.status[..3].parse().unwrap(), &String::from_utf8_lossy(&r.body), 1000).unwrap();
    // it goes on: every refusal is the owner's answer, as before
    for (n, why) in [("b1", crate::agents::NO_ACTOR), ("b2", crate::agents::UNSURE), ("b3", "too many messages are waiting for this thread")] {
        *says.0.lock().unwrap() = why; let r = send(n, "turn.start").await; let h = after(&r);
        assert_eq!((r.status, h.state.as_str(), h.why.as_str()), ("200 OK", "refused", why));
    }
    // it ends while the message is with its agent
    *says.0.lock().unwrap() = "ends"; let r = send("e1", "turn.start").await; assert!(is_not_ready(&r), "{}", r.status);
    let h = after(&r); assert_eq!((h.state.as_str(), h.next), ("away", 1000 + farsend::backoff_ms(1)), "the sender keeps it and tries again");
    // and what comes after that: no agent is asked
    *says.0.lock().unwrap() = crate::agents::NO_ACTOR; let n = ran();
    for n in ["e2", "e1"] { assert!(is_not_ready(&send(n, "turn.start").await), "{n}"); }
    assert_eq!(ran(), n);
    assert_eq!(send("e4", "thread.rename").await.status, "200 OK", "anything else is answered as before");
}
