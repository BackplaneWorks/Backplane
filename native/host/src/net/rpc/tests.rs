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
#[tokio::test] async fn far_route_here_stays() {
    // the law's case: turn.start on thread t1 with a text that looks like an id elsewhere (`a~b`) is not about a thing elsewhere: it runs here, params as sent
    let (b, _fb) = side("rb2", false, false).await;
    let rec = Rec::new(ALL); b.hub.register_rpc(rec.clone());
    let p = json!({"thread": "t1", "text": "a~b"});
    let r = ask(&b, 3, "turn.start", p.clone()).await;
    assert_eq!(r["ok"], true, "{r}"); assert_eq!(r["id"], 3);
    assert_eq!(rec.seen(), vec![("turn.start".to_string(), p)], "a local handler ran with the params unchanged");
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
#[tokio::test]
async fn proxy_gateway_errors_mark_the_home_away_until_the_hub_answers() {
    use std::sync::atomic::{AtomicU16, Ordering};
    let code = Arc::new(AtomicU16::new(502));
    let reply_code = code.clone();
    let extra: Extra = Arc::new(move |_, req| {
        let code = reply_code.load(Ordering::Relaxed);
        Box::pin(async move {
            let status = match code {
                502 => "502 Bad Gateway", 503 => "503 Service Unavailable", 504 => "504 Gateway Timeout",
                _ => "501 Not Implemented",
            };
            (req.route() == "/far/rpc").then(|| HttpReply::text(status, "upstream response"))
        })
    });
    let a = node_extra("home-proxy-a", false, false, Some(extra)).await;
    let (b, _) = side("home-proxy-b", false, false).await;
    let link = link(&a, &b, true).await;
    b.hub.commit(&json!({"$":"SettingSet","key":"home.at","value":json!({"link":link}).to_string(),"at":1})).await.unwrap();
    let mut since = None;
    for unavailable in [502, 503, 504] {
        code.store(unavailable, Ordering::Relaxed);
        crate::mirror::ask_origins(&b.hub, &link).await;
        let home = crate::net::home::now(&b.hub).await;
        assert_eq!(home["online"], false);
        assert_eq!(home["canMoveHere"], false);
        let at = home["awaySince"].as_u64().expect("the outage has a start");
        assert_eq!(*since.get_or_insert(at), at);
    }
    code.store(501, Ordering::Relaxed);
    crate::mirror::ask_origins(&b.hub, &link).await;
    let home = crate::net::home::now(&b.hub).await;
    assert_eq!(home["online"], true);
    assert_eq!(home["canMoveHere"], true);
    assert!(home.get("awaySince").is_none());
}

#[tokio::test] async fn far_a_hub_on_a_copy_takes_no_far_rpc() {
    let (a, fa) = side("ra8", true, false).await;
    let p = PReq { method: "POST".into(), target: "/far/rpc".into(), headers: vec![], body: b"{}".to_vec(), trusted: false, own_device: false , peer: String::new()};
    let r = serve_with(true, &fa, &a.hub, &p).await;
    assert_eq!(r.status, "403 Forbidden"); assert_eq!(String::from_utf8_lossy(&r.body), "a hub on a copied log does not take /far/rpc");
    // (not left to the missing secret: the same request without the gate is refused for another reason)
    assert_eq!(serve_with(false, &fa, &a.hub, &p).await.status, "401 Unauthorized");
}
#[tokio::test] async fn far_owner_link_posts_only_to_an_own_machine_and_reaches_owner_mail() {
    let (a, _fa) = side("ra5", true, false).await; let (b, fb) = side("rb5", false, false).await;
    let l = link(&a, &b, false).await;
    let lk = Link { sync: fb.clone(), hub: Arc::downgrade(&b.hub), copy: false };
    assert_eq!(lk.post(&l, json!({"m":"owner.mail","p":{}}).to_string()).await, None, "not the owner's machine: nothing is sent");
    for n in [&a, &b] { n.hub.commit(&json!({"$":"SettingSet","key":format!("peer.own.{l}"),"value":"approved","at":1})).await.unwrap(); }
    // (A has no bots here: the request reached its owner.mail branch, which says so)
    let r = lk.post(&l, json!({"m":"owner.mail","p":{}}).to_string()).await.expect("sent");
    assert_eq!(r, (503, "bots are not running".to_string()), "signed, owner-only, and it reached the owner.mail branch");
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

#[test] fn far_params_name_the_machine_and_come_back_local() {
    let p = json!({"thread":"m1~t7","title":"x","project":"m1~p","other":"m1~z"});
    assert_eq!(far::params_link(&p), "m1");
    assert_eq!(far::params_local(&p, "m1"), json!({"thread":"t7","title":"x","project":"p","other":"m1~z"}), "only the naming keys are renamed");
    assert_eq!(far::params_link(&json!({"on":"box","thread":"t"})), "box");
    assert_eq!(far::params_link(&json!({"thread":"t","on":"m1~x"})), "");
    assert_eq!(far::params_link(&json!({"thread":"t"})), "");
    assert_eq!(far::reply_on(json!({"t":"reply","id":0,"ok":true,"thread":"n9"}), &json!(5), "m1"), json!({"t":"reply","id":5,"ok":true,"thread":"m1~n9"}));
    assert_eq!(far::reply_on(json!({"t":"reply","id":0,"ok":true,"result":{"diff":"x","thread":"n9"}}), &json!(5), "m1")["result"]["thread"], "m1~n9", "a Diff of a thread there names it as this hub shows it");
    assert!(far::may("thread.rename") && !far::may("thread.delete") && !far::may("turn.stop"));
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

/// The owner's viewer method: it pushes a frame to whoever asked (as the plots do), and answers.
struct Viewer(Mutex<Vec<(String, u64)>>);
impl RpcHandler for Viewer {
    fn methods(&self) -> &'static [&'static str] { &["kicad.watch", "kicad.info"] }
    fn call<'a>(&'a self, h: &'a Arc<Hub>, w: &'a Caller, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            self.0.lock().unwrap().push((m.to_string(), w.client));
            if m == "kicad.watch" && p["kind"] != "" { h.push(w.client, json!({"t":"plot","key":"0|/r|","none":"drawn on the owner"})); h.push_raw(w.client, vec![9, 8, 7]); }
            vec![json!({"t":"reply","id":id,"ok":true,"result":{"keys":["0|/r|"],"root":p["root"],"on":p["on"]}})]
        })
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn far_a_window_watches_a_project_of_another_machine_and_the_frames_it_draws_come_here() {
    let (a, _fa) = side("va1", false, false).await; let (b, _fb) = side("vb1", false, false).await;
    let v = Arc::new(Viewer(Default::default())); a.hub.register_rpc(v.clone());
    let l = link(&a, &b, true).await;
    let client = b.hub.fresh_client(); let mut ob = b.hub.attach(client);
    let mut c = Conn { local_view_socket: false, sent: vec![], client, gen: "t".into(), view_id: String::new(), target: Value::Null, cbor: false, lastrev: 0 };
    // the watch names the machine; the reply is the owner's, and what the owner draws arrives as pushes to this window
    let sent = b.hub.request(&mut c, &json!({"id": 5, "m": "kicad.watch", "p": {"kind":"board","root":"/r","path":"","tree":"","on": l}})).await;
    assert!(sent.is_empty(), "the answer comes later: the connection never waits on another machine");
    let (mut reply, mut plot, mut raw) = (None, None, None);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline && (reply.is_none() || plot.is_none() || raw.is_none()) {
        match tokio::time::timeout(std::time::Duration::from_secs(3), ob.recv()).await {
            Ok(Some(crate::hub::Out::Value(f))) => if f["t"] == "reply" { reply = Some(f) } else if f["t"] == "plot" { plot = Some(f) },
            Ok(Some(crate::hub::Out::Raw(r))) => raw = Some(r), _ => {} }
    }
    let r = reply.expect("a reply"); assert_eq!((r["id"].clone(), r["ok"].clone(), r["result"]["root"].clone()), (json!(5), json!(true), json!("/r")));
    assert!(r["result"]["on"].is_null(), "the owner is not told to send it on: {r}");
    assert_eq!(plot.expect("the owner's plot frame")["none"], "drawn on the owner"); assert_eq!(raw.expect("a binary frame as it was"), vec![9, 8, 7]);
    // a read about a piece names only the plot's key: it goes where the watch is
    let sent = b.hub.request(&mut c, &json!({"id": 6, "m": "kicad.info", "p": {"key":"0|/r|","at":1,"idx":2}})).await;
    assert!(sent.is_empty(), "{sent:?}");
    let got = loop { match tokio::time::timeout(std::time::Duration::from_secs(5), ob.recv()).await { Ok(Some(crate::hub::Out::Value(f))) if f["id"] == 6 => break f, Ok(Some(_)) => {}, _ => panic!("no answer to the read") } };
    assert_eq!(got["ok"], true);
    let seen = v.0.lock().unwrap().clone(); assert_eq!(seen.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["kicad.watch", "kicad.info"], "both ran on the owner");
    assert_eq!(seen[0].1, seen[1].1, "for the same window of its own");
    // the owner takes viewer reads only from its own machines, and only the viewers'
    let bad = signed(&b, &a, &l, json!({"id":0,"m":"viewer.call","p":{"sub":1,"m":"turn.start","p":{}}})).await; assert_eq!(bad.code, 200);
    assert_eq!(serde_json::from_str::<Value>(&bad.body).unwrap()["ok"], false, "{}", bad.body);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn far_a_drawing_an_agent_shows_is_shown_in_the_windows_of_the_other_machine() {
    let (a, _fa) = side("va2", false, false).await; let (b, _fb) = side("vb2", false, false).await;
    let l = link(&a, &b, true).await;
    let client = b.hub.fresh_client(); let mut ob = b.hub.attach(client);
    a.hub.far_announce("viewer.show", &json!({"thread": "t9", "path": "/r/x.kicad_pcb", "kind": "board"})).await;
    let f = loop { match tokio::time::timeout(std::time::Duration::from_secs(5), ob.recv()).await { Ok(Some(crate::hub::Out::Value(f))) if f["t"] == "view" => break f, Ok(Some(_)) => {}, _ => panic!("nothing shown") } };
    assert_eq!((f["thread"].clone(), f["kind"].clone(), f["path"].clone()), (json!(format!("{l}~t9")), json!("board"), json!("/r/x.kicad_pcb")), "the thread is the owner's, named through the link");
}

/// A link that moved (or whose stored address was never reachable) says where it is, signed by the link's own secret; the other machine keeps the new address only
/// when the link is approved and the address answers.
#[tokio::test] async fn a_link_that_moved_says_so_signed_and_the_other_machine_keeps_the_new_address() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (a, _fa) = side("addr-a", false, false).await; let (b, _fb) = side("addr-b", false, false).await;
    let id = link(&a, &b, true).await;
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let moved = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { loop { let Ok((mut c, _)) = l.accept().await else { return }; tokio::spawn(async move { let mut x = [0u8; 512]; let _ = c.read(&mut x).await; let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}").await; }); } });
    // b holds a wrong address for a
    b.hub.commit(&json!({"$":"PeerSet","id":id,"name":"","url":"http://127.0.0.1:1","revoked":false,"at":4})).await.unwrap(); settle().await;
    assert_eq!(b.p.table.with(|t| t.url(&id)), "http://127.0.0.1:1");
    let say = |u: &str| { let body = nonced(&json!({"id":0,"m":"peer.address","p":{"url":u}}).to_string()); let (home, to, id) = (a.home.clone(), url(&b), id.clone()); async move { botnet::to_peer(&home, &to, &id, now(), "/far/rpc", true, &body).await } };
    let r = say("http://127.0.0.1:2").await; assert_eq!(r.code, 409, "an address that does not answer is not kept: {}", r.body);
    assert_eq!(b.p.table.with(|t| t.url(&id)), "http://127.0.0.1:1");
    let r = say(&moved).await; assert_eq!(r.code, 200, "{}", r.body);
    assert_eq!(b.p.table.with(|t| t.url(&id)), moved, "the new address is kept");
    assert_eq!(say(&moved).await.code, 200, "the same again changes nothing");
    assert_eq!(say("ftp://x").await.code, 400);
    // a link nobody approved is not believed
    for n in [&a, &b] { n.hub.commit(&json!({"$":"SettingSet","key":format!("peer.own.{id}"),"value":"","at":9})).await.unwrap(); } settle().await;
    let r = say("http://127.0.0.1:3").await; assert_eq!(r.code, 403, "{}", r.body);
    // and the secret is the link's: another machine's request with no signature is not heard
    let r = botnet::plain(&format!("{}/far/rpc", url(&b))).await; assert_eq!(r.code, 401);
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
    out.hold_m(&format!("{l}~t"), &l, "mcp.call", "fs1", json!({"tool":"thread_send","from":"t9","args":{"threadId":"t","text":"look again","_msg":"fs1"}}), farsend::now_ms());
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
        let out = Outbox::open(None); out.hold(&format!("{l}~t"), &l, json!({"thread":"t","text":"go on","msg":"fc1"}), farsend::now_ms());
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

/// End-to-end paired-hub browser session (macOS local hub `b` paired to Linux remote hub `a`):
/// tab list sync (`browser.tabs.<l>~t9`), frame proxying (`GET /bots/<l>~t9/screen.jpg` + `%7E`),
/// interactive toolbar/mouse/handback over `/far/rpc`, `drive` sync, and refusal of remote loopback `attach`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn far_remote_browser_syncs_tabs_screen_and_interactive_handoff() {
    use crate::plat::fs::PermissionsExt;
    const STANDIN: &str = "#!/bin/sh\nwhile IFS= read -r l; do\n  printf '%s\\n' \"$l\" >> \"$(dirname \"$0\")/standin.log\"\n  id=$(printf '%s' \"$l\" | sed 's/.*\"id\":\\([0-9]*\\).*/\\1/')\n  printf '{\"id\":%s,\"ok\":true,\"result\":{\"width\":1280,\"height\":800}}\\n' \"$id\"\ndone\n";

    let (a, _fa) = side("br-a", true, false).await;
    let (b, _fb) = side("br-b", false, false).await;
    let l = link(&a, &b, true).await;

    // Install stand-in browser helper on remote Linux hub `a` and start browser drivers on both hubs.
    let exe_a = a.home.join("backplane-browser");
    std::fs::write(&exe_a, STANDIN).unwrap();
    std::fs::set_permissions(&exe_a, std::fs::Permissions::from_mode(0o755)).unwrap();
    {
        static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _g = ENV.lock().unwrap();
        std::env::set_var("BACKPLANE_BROWSER", &exe_a);
        crate::term::start(a.hub.clone());
        crate::term::start(b.hub.clone());
    }

    // Create thread `t9` on remote hub `a` and wait for feed index to see it.
    a.hub.commit(&json!({"$":"ThreadCreated","id":"t9","project":"","title":"Remote Browser","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1})).await.unwrap();
    settle().await;
    let far_id = format!("{l}~t9");

    // 1. Agent opens a page on remote hub `a`: tabs + JPEG frame appear on `b` (`browser.tabs.<l>~t9` and `/bots/<l>~t9/screen.jpg`).
    std::fs::create_dir_all(a.home.join("shots")).unwrap();
    std::fs::write(a.home.join("shots/t9.jpg"), b"REMOTE-JPEG-FRAME").unwrap();
    let br_a = crate::term::browser::get(&a.hub).unwrap();
    let tabs_json = json!({"event":"tabs","page":"t9","url":"https://example.com/captcha","tabs":[{"id":"1","title":"Check","url":"https://example.com/captcha","active":true}]}).to_string();
    br_a.line(&tabs_json).await;

    let mut got_tabs = false;
    for _ in 0..40 {
        if b.hub.info_frame()["info"][format!("browser.tabs.{far_id}")].as_str().is_some_and(|s| s.contains("example.com/captcha")) {
            got_tabs = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(got_tabs, "paired hub `b` must receive remote tab list `browser.tabs.{far_id}`");

    let req_raw = crate::auth::Req::new("GET", &format!("/bots/{far_id}/screen.jpg"), vec![]);
    let res_raw = b.hub.http_for(&format!("/bots/{far_id}/screen.jpg")).unwrap().call(&b.hub, &req_raw).await;
    assert_eq!((res_raw.status, res_raw.ctype.as_str(), res_raw.body.as_slice()), ("200 OK", "image/jpeg", &b"REMOTE-JPEG-FRAME"[..]));

    let encoded_path = format!("/bots/{l}%7Et9/screen.jpg");
    let req_enc = crate::auth::Req::new("GET", &encoded_path, vec![]);
    let res_enc = b.hub.http_for(&encoded_path).unwrap().call(&b.hub, &req_enc).await;
    assert_eq!((res_enc.status, res_enc.body.as_slice()), ("200 OK", &b"REMOTE-JPEG-FRAME"[..]));

    // 2. Remote user on `b` navigates (takes over), drags a CAPTCHA slider, and hands back over `/far/rpc`.
    let r_open = ask(&b, 10, "bots.browser", json!({"bot": far_id, "op": "open"})).await;
    assert_eq!(r_open["ok"], true, "remote open must succeed synchronously: {r_open}");

    let r_nav = ask(&b, 11, "bots.browser", json!({"bot": far_id, "op": "toolbar", "command": "navigate", "url": "example.com/login"})).await;
    assert_eq!(r_nav["ok"], true, "remote toolbar navigate must succeed: {r_nav}");
    assert!(!br_a.agent_drives_ok("t9").await, "remote hub `a` must hold takeover while user drives");

    let mut got_drive = false;
    for _ in 0..40 {
        if b.hub.info_frame()["info"][format!("drive.{far_id}")].as_str() == Some("takeover") {
            got_drive = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(got_drive, "paired hub `b` must mirror drive state for Hand back button");

    let (ok_blocked, _) = crate::term::browser::preview(&a.hub, "t9", "preview_status", &json!({})).await;
    assert!(!ok_blocked, "agent preview_* on `a` must be refused while user on `b` has takeover");

    for (i, t) in ["down", "move", "up"].iter().enumerate() {
        let r = ask(&b, 12 + i as u64, "bots.browser", json!({"bot": far_id, "op": "mouse", "type": t, "x": 200 + i * 150, "y": 300})).await;
        assert_eq!(r["ok"], true, "mouse {t} failed: {r}");
    }

    // 3. Remote attach over `/far/rpc` MUST be refused (cannot attach `b`'s loopback CEF to `a`).
    let r_attach = ask(&b, 20, "bots.browser", json!({"bot": far_id, "op": "attach", "endpoint": "http://127.0.0.1:9222"})).await;
    assert_eq!(r_attach["ok"], false, "far attach must be refused: {r_attach}");

    // 4. User clicks Hand back on `b`: takeover clears on `a` and `b`, and agent resumes on the same page.
    let r_back = ask(&b, 21, "bots.browser", json!({"bot": far_id, "op": "handback"})).await;
    assert_eq!(r_back["ok"], true, "handback failed: {r_back}");
    assert!(br_a.agent_drives_ok("t9").await);
    let (ok_resumed, _) = crate::term::browser::preview(&a.hub, "t9", "preview_status", &json!({})).await;
    assert!(ok_resumed, "agent preview_* on `a` must resume after remote handback");
}
