//! Two throwaway hubs: A is the owner (it signs pushes and answers pulls with a canned log), B mirrors. Real curl over
//! loopback; no real peers. The routes B serves are `FarRoutes` behind the same front the peering tests use.
use super::*;
use crate::net::peering::tests::{know, link_by_code, live_ids, node, node_extra, settle, url, Extra, Node};
use crate::net::{botnet, farstore::FarStore};
use std::sync::atomic::{AtomicUsize, Ordering};

fn it(n: u64, c: Value) -> Value { json!({"n": n, "c": c}) }
fn thread(n: u64, id: &str) -> Value { it(n, json!({"$":"ThreadCreated","id":id,"project":"","title":"T","env":"","branch":"","worktree":"","provider":"claude","model":"","at":n})) }
fn msg(n: u64, th: &str, text: &str) -> Value { it(n, json!({"$":"MessagePosted","thread":th,"msg":format!("m{n}"),"role":if n % 2 == 0 { "user" } else { "assistant" },"text":text,"at":n})) }

/// B's front: /far/push goes to its FarSync.
async fn mirror(tag: &str) -> (Node, Arc<FarSync>) {
    let slot: Arc<Mutex<Option<Arc<FarSync>>>> = Arc::new(Mutex::new(None));
    let s2 = slot.clone();
    let extra: Extra = Arc::new(move |hub, req| { let s = s2.lock().unwrap().clone(); Box::pin(async move {
        let s = s?; if req.route() != "/far/push" || req.method != "POST" { return None }
        Some(s.push(&hub, &req).await) }) });
    let b = node_extra(tag, false, false, Some(extra)).await;
    let fs = FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone());
    *slot.lock().unwrap() = Some(fs.clone());
    (b, fs)
}
/// A links with B (through the proof path) and both know each other.
async fn linked(a: &Node, b: &Node) -> String {
    know(a, b); know(b, a);
    // (paired by a code and an approval: that is what makes it the owner's)
    let l = link_by_code(b, a).await; assert_eq!(live_ids(b), vec![l.clone()]);
    l
}
async fn push(a: &Node, b: &Node, link: &str, body: Value) -> botnet::Resp {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    botnet::to_peer(&a.home, &url(b), link, now, "/far/push", true, &body.to_string()).await
}

#[tokio::test] async fn far_push_from_the_owner_lands_in_the_mirror_not_the_log() {
    let a = node("fa1", false).await; let (b, fs) = mirror("fb1").await;
    let link = linked(&a, &b).await;
    fs.store.take(&link, "e1", 0, 0, &[]).unwrap(); //
    let n0 = b.hub.store.len();
    let r = push(&a, &b, &link, json!({"epoch":"e1","since":0,"head":2,"items":[thread(1, "t9"), msg(2, "t9", "hello from A")]})).await;
    assert_eq!((r.code, r.body.as_str()), (200, r#"{"ok":true}"#));
    let lid = format!("{link}~t9");
    assert_eq!(fs.store.head(&link), 2);
    use crate::api::FarView;
    assert!(fs.store.has(&lid)); assert_eq!(fs.store.page(&lid, 0, 32).unwrap().rows[0].text, "hello from A");
    assert_eq!(b.hub.store.len(), n0, "B's log is untouched: a mirror is not in it");
}

#[tokio::test] async fn far_push_is_refused_from_a_stranger_a_replay_and_a_machine_sync_is_off_for() {
    let a = node("fa2", false).await; let (b, fs) = mirror("fb2").await;
    let link = linked(&a, &b).await;
    fs.store.take(&link, "e", 0, 0, &[]).unwrap();
    let body = json!({"epoch":"e","since":0,"head":1,"items":[thread(1, "t")]});
    let nth = |n: u64| { let mut b = body.clone(); b["note_n"] = json!(n); b }; // (each signed body distinct: a signature is accepted once)
    // unsigned: 401 (the intake)
    let r = botnet::plain(&format!("{}/far/push", url(&b))).await; assert_eq!(r.code, 401, "{}", r.body);
    // not an owner's machine: a link that exists but is not verified
    let c = node("fc2", false).await; know(&c, &b); know(&b, &c);
    let paired = link_by_code(&b, &c).await;
    for n in [&b, &c] { n.hub.commit(&json!({"$":"SettingSet","key":format!("peer.own.{paired}"),"value":"","at":3})).await.unwrap(); } settle().await;
    let other: Vec<String> = live_ids(&b).into_iter().filter(|x| *x != link).collect(); assert_eq!(other.len(), 1);
    know(&b, &a); // (know replaces the list: B finds A again)
    let r = push(&c, &b, &other[0], body.clone()).await;
    assert_eq!((r.code, r.body.as_str()), (403, "threads are shared with the owner's own machines"), "linked but unverified");
    // sync off for A's name: 403
    let name = b.p.table.with(|p| p.peer(&link).unwrap().name.clone());
    b.hub.commit(&json!({"$":"SettingSet","key":format!("sync.{}", name.to_lowercase()),"value":"off","at":2})).await.unwrap();
    assert_eq!(push(&a, &b, &link, nth(1)).await.code, 403);
    b.hub.commit(&json!({"$":"SettingSet","key":format!("sync.{}", name.to_lowercase()),"value":"","at":3})).await.unwrap();
    assert_eq!(push(&a, &b, &link, nth(2)).await.code, 200);
    // the same signed bytes again are a replay
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let s = botnet::peer_secret(&a.home, &link); let raw = body.to_string();
    let first = botnet::signed(&a.home, &url(&b), &link, &s, now, "/far/push", true, &raw).await; let again = botnet::signed(&a.home, &url(&b), &link, &s, now, "/far/push", true, &raw).await;
    assert_eq!((first.code, again.code), (200, 401));
    assert_eq!(fs.store.head(&link), 1);
}

#[tokio::test] async fn far_a_gap_or_another_epoch_makes_the_mirror_pull_from_the_owner() {
    // A answers POST /far/log with a canned history in two pages
    let calls = Arc::new(AtomicUsize::new(0)); let c2 = calls.clone();
    let log: Extra = Arc::new(move |_hub, req| { let c = c2.clone(); Box::pin(async move {
        if req.route() != "/far/log" { return None }
        let o: Value = serde_json::from_slice(&req.body).unwrap(); let since = o["since"].as_u64().unwrap();
        c.fetch_add(1, Ordering::SeqCst);
        let body = if since == 0 { json!({"since":0,"catalog":[{"id":"proj","title":"P","at":3,"n":3}],"head":2,"items":[thread(1, "t"), msg(2, "t", "one")],"more":true,"epoch":"E"}) }
            else { json!({"since":since,"catalog":[{"id":"proj","title":"P","at":3,"n":3}],"head":3,"items":[msg(3, "t", "two")],"more":false,"epoch":"E"}) };
        Some(HttpReply { status: "200 OK", ctype: "application/json".into(), extra: String::new(), body: body.to_string().into_bytes() }) }) });
    let a = node_extra("fa3", false, false, Some(log)).await; let (b, fs) = mirror("fb3").await;
    let link = linked(&a, &b).await;
    // a push that starts past B's head (0) is a gap: the answer is ok, then B pulls both pages
    push(&a, &b, &link, json!({"epoch":"E","since":2,"head":3,"items":[msg(3, "t", "two")]})).await;
    for _ in 0..100 { if fs.store.head(&link) == 3 { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await }
    assert_eq!(fs.store.head(&link), 3, "pulled to the end");
    assert_eq!(calls.load(Ordering::SeqCst), 2, "two pages");
    use crate::api::FarView;
    assert_eq!(fs.store.page(&format!("{link}~t"), 0, 32).unwrap().rows.len(), 2);
    assert_eq!(fs.catalog(&link)[0]["id"], "proj", "the catalog of the first page is kept");
    // a push in another epoch is only a hint: nothing is taken from it, the mirror pulls
    let before = calls.load(Ordering::SeqCst);
    push(&a, &b, &link, json!({"epoch":"OTHER","since":3,"head":4,"items":[msg(4, "t", "late old push")]})).await;
    for _ in 0..100 { if calls.load(Ordering::SeqCst) > before { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await }
    assert!(calls.load(Ordering::SeqCst) > before, "it pulled");
    assert!(!fs.store.page(&format!("{link}~t"), 0, 32).map_or(false, |p| p.rows.iter().any(|r| r.text == "late old push")), "the push itself was not trusted");
}
#[test] fn far_own_link_needs_live_verified_not_off_and_found() {
    let mut p = Peers::default();
    let ps = |id: &str, name: &str, rev: bool| json!({"$":"PeerSet","id":id,"name":name,"url":"http://100.2.0.1:3787","revoked":rev,"at":1});
    p.fold(&ps("p1", "desk", false));
    let j = json!({"self":{"name":"me","url":"http://100.1.0.1:3787","domain":""},"peers":[{"name":"desk","url":"http://100.2.0.1:3787"}]});
    assert!(!own_link(&p, &j, "p1"), "unverified");
    p.fold(&json!({"$":"SettingSet","key":"peer.own.p1","value":"approved","at":1})); assert!(own_link(&p, &j, "p1"));
    assert!(!own_link(&p, &j, "p2"), "unknown"); assert!(!own_link(&p, &json!({"self":{},"peers":[]}), "p1"), "not found by this hub");
    assert!(own_link(&p, &json!({}), "p1"), "a restart: the machine finder has not published yet, an approved link still is the owner's own");
    assert!(!own_link(&p, &json!({}), "p2"), "unknown stays unknown while it has not");
    p.fold(&json!({"$":"SettingSet","key":"sync.desk","value":"off","at":2})); assert!(!own_link(&p, &j, "p1")); assert!(!own_link(&p, &json!({}), "p1"), "sync off holds before the finder too");
    p.fold(&json!({"$":"SettingSet","key":"sync.desk","value":"","at":3})); p.fold(&json!({"$":"SettingSet","key":"peer.own.p1","value":"no","at":3})); assert!(!own_link(&p, &j, "p1"), "the owner said it is not theirs");
    p.fold(&json!({"$":"SettingSet","key":"peer.own.p1","value":"tailnet","at":4})); p.fold(&ps("p1", "", true)); assert!(!own_link(&p, &j, "p1"), "revoked");
}

/// A presenter that counts what it is told, to see the seam: restart, fold the log again (the hub's), then the mirrors.
struct Spy { restarts: std::sync::atomic::AtomicUsize, order: Arc<Mutex<Vec<String>>>, fail_restart: bool }
impl crate::presenter::Presenter for Spy {
    fn name(&self) -> &'static str { "spy" }
    fn fold<'a>(&'a self, f: &'a Value) -> crate::presenter::Fut<'a, ()> { let o = self.order.clone(); let t = f["t"].as_str().unwrap_or("?").to_string(); let n = f["items"].as_array().map_or(0, Vec::len); Box::pin(async move { o.lock().unwrap().push(format!("{t}:{n}")); Ok(()) }) }
    fn view<'a>(&'a self, _p: &'a Value) -> crate::presenter::Fut<'a, Value> { Box::pin(async { Ok(json!({})) }) }
    fn restart(&self) -> crate::presenter::Fut<'_, ()> {
        self.restarts.fetch_add(1, std::sync::atomic::Ordering::SeqCst); self.order.lock().unwrap().push("restart".into());
        let fail = self.fail_restart; Box::pin(async move { if fail { anyhow::bail!("would not restart") } Ok(()) })
    }
}
fn thread_item(n: u64, id: &str) -> Item { Item { n, c: json!({"$":"ThreadCreated","id":id,"project":"","title":"T","env":"","branch":"","worktree":"","provider":"claude","model":"","at":n}) } }
async fn spy_hub(tag: &str, fail_restart: bool) -> (Arc<Hub>, Arc<Spy>, Arc<Mutex<Vec<String>>>, crate::plat::tmp::TempDir) {
    let order = Arc::new(Mutex::new(vec![]));
    let h = crate::plat::tmp::dir(&format!("forget-{tag}"));
    let spy = Arc::new(Spy { restarts: Default::default(), order: order.clone(), fail_restart });
    let hub = Hub::start(crate::hub::Cfg { home: h.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() }, spy.clone()).await.unwrap();
    (hub, spy, order, h)
}
/// Through `FarSync::take`, a batch of another epoch: the presenter is restarted, given the log and then only the new history, once.
#[tokio::test] async fn far_a_new_epoch_makes_the_presenter_forget_the_old_rows_and_take_the_mirrors_again() {
    let (hub, spy, order, h) = spy_hub("reset", false).await;
    let b = node("fg1", false).await;
    let store = FarStore::open(&h).unwrap(); hub.set_mirror_feed(Arc::new(Refeed(store.clone())));
    let fs = FarSync::new(store.clone(), b.p.clone());
    assert!(!fs.take(&hub, "L", "old", 0, 2, vec![thread_item(1, "t"), Item { n: 2, c: json!({"$":"MessagePosted","thread":"t","msg":"m1","role":"user","text":"old","at":2}) }]).await.unwrap());
    assert!(order.lock().unwrap().iter().any(|x| x == "changes:2"), "an ordinary batch is folded: {:?}", order.lock().unwrap());
    order.lock().unwrap().clear();
    fs.take(&hub, "L", "new", 0, 1, vec![thread_item(1, "u")]).await.unwrap();
    let o = order.lock().unwrap().clone();
    assert_eq!(spy.restarts.load(Ordering::SeqCst), 1, "{o:?}");
    assert_eq!(o.first().map(String::as_str), Some("restart"), "restart first: {o:?}");
    let folds: Vec<&String> = o.iter().filter(|x| x.starts_with("changes:") && *x != "changes:0").collect();
    assert_eq!(folds, vec!["changes:1"], "the new history once (given by the replay, not folded again by the batch), never the old: {o:?}");
    assert!(o.iter().position(|x| x == "changes:1") > o.iter().position(|x| x == "restart"), "after the restart: {o:?}");
    let _ = std::fs::remove_dir_all(h);
}

// ---- the sidebar's display-only mirror state (crate::mirror) ----
fn proj_item(n: u64, id: &str, title: &str) -> Item { Item { n, c: json!({"$":"ProjectCreated","id":id,"title":title,"root":"/r","at":n}) } }
fn side_params() -> Value { json!({"target":{"kind":"recent","id":""},"nativeSidebar":1,"nativeKey":"00112233445566778899aabbccddeeff","hub":"h","generation":"g","epoch":"e","viewId":"v","revision":1,"now":1_000_000_000u64,"session":{"rid":1,"open":{},"drafts":{}}}) }
fn side(hub: &Arc<Hub>, own: &crate::state::State) -> Vec<Value> {
    let v = hub.mirrors().shown(|far| crate::present::screen::recent_far(own, far, &side_params())).expect("the sidebar is drawn");
    v["shown"]["projects"].as_array().unwrap().clone()
}

/// (e) Remove in Settings → Machines: the machine's rows leave the views and its mirror leaves the disk; it does not come back with a start.
#[tokio::test] async fn far_a_removed_machine_leaves_the_views_and_the_disk() {
    let a = node("fa5", false).await; let (b, fs) = mirror("fb5").await;
    let link = linked(&a, &b).await;
    b.hub.set_far(fs.store.clone());
    b.hub.mirrors().set_names({ let p = b.p.clone(); Arc::new(move || shown_names(&p)) });
    fs.store.take(&link, "e", 0, 0, &[]).unwrap();
    fs.take(&b.hub, &link, "e", 0, 1, vec![proj_item(999_000, "p1", "Far")]).await.unwrap();
    let own = crate::state::State::new();
    assert_eq!(side(&b.hub, &own).len(), 1);
    assert!(gone_links(&fs.store, &b.p).is_empty(), "a live link's mirror is kept");
    use crate::api::{Caller, RpcHandler};
    // the first press only asks, and Cancel leaves everything as it was
    for (action, asked) in [("machine-remove-ask", link.as_str()), ("machine-remove-cancel", ""), ("machine-remove-ask", link.as_str())] {
        let r = crate::net::peerrpc::PeerRpc(b.p.clone()).call(&b.hub, &Caller { gen: String::new(), client: 1 }, &json!(1), "machines.page.act", &json!({"action": action, "value": link})).await.remove(0);
        assert_eq!(r["ok"], true, "{r}"); settle().await;
        assert_eq!(b.hub.info_now()["machine.remove.ask"].as_str().unwrap_or(""), asked, "{action}");
        assert!(b.p.table.with(|t| !t.gone(&link)) && side(&b.hub, &own).len() == 1, "{action} removes nothing");
    }
    let r = crate::net::peerrpc::PeerRpc(b.p.clone()).call(&b.hub, &Caller { gen: String::new(), client: 1 }, &json!(1), "machines.page.act", &json!({"action": "machine-remove", "value": link})).await.remove(0);
    assert!(b.hub.info_now()["machine.remove.ask"].is_null(), "and the question is over");
    assert_eq!(r["ok"], true, "{r}"); settle().await;
    assert!(side(&b.hub, &own).is_empty(), "its rows are gone");
    assert!(hub_mirror_gone(&b.hub, &link), "the display mirror forgot it");
    assert!(!fs.store.links().contains(&link) && !b.home.join(format!("far/{link}.jsonl")).exists(), "and its files");
    assert!(!FarStore::open(&b.home).unwrap().links().contains(&link), "it does not come back after a restart");
}
/// What waited for a removed machine: the person's text is kept under its thread's title, and the threads here that sent something there or were to move hear it.
#[tokio::test] async fn far_what_waited_for_a_removed_machine_comes_back() {
    use crate::net::farsend::{unlinked, Outbox};
    let a = node("fa7", false).await; let (b, fs) = mirror("fb7").await;
    let link = linked(&a, &b).await;
    b.hub.set_far(fs.store.clone());
    fs.store.take(&link, "e", 0, 0, &[]).unwrap();
    fs.take(&b.hub, &link, "e", 0, 1, vec![thread_item(1, "t")]).await.unwrap(); settle().await;
    let far = format!("{link}~t"); let title = b.hub.mirrors().title(&link, &far); assert!(!title.is_empty());
    for t in ["here", "mover"] { b.hub.commit(&json!({"$":"ThreadCreated","id":t,"project":"","title":t,"env":"","branch":"","worktree":"","provider":"claude","model":"","at":1})).await.unwrap(); }
    let out = Outbox::open(None);
    out.hold(&far, &link, json!({"thread":"t","text":"please look","msg":"m1"}), 1).unwrap();
    out.hold_m(&far, &link, "mcp.call", "a1", json!({"tool":"thread_send","from":"here","args":{"text":"hi"}}), 1).unwrap();
    out.hold_m("mover", &link, "home.thread_adopt", "mv1", json!({"thread":"mover"}), 1).unwrap();
    // another one is on its way at that moment: it comes back when that is over, with its thread's title, although the thread is gone by then
    out.hold("L2~x", "L2", json!({"thread":"x","text":"other","msg":"o1"}), 1).unwrap();
    let late = Outbox::open(None); late.hold(&far, &link, json!({"thread":"t","text":"on its way","msg":"m2"}), 1).unwrap();
    let trips = late.take_due(5); assert_eq!(trips.len(), 1);
    unlinked(&b.hub, &late, &link, "box").await;
    assert_eq!((late.items().len(), late.returned().len()), (1, 0), "not touched while it is sent");
    let from = b.hub.store.len();
    unlinked(&b.hub, &out, &link, "box").await;
    assert_eq!(out.items().len(), 1, "another machine's stays"); let _ = out.remove("L2~x", "o1");
    b.hub.mirrors().forget(&link); drop(trips);
    for _ in 0..500 { if late.items().is_empty() { break } tokio::time::sleep(std::time::Duration::from_millis(20)).await }
    let r = late.returned(); assert_eq!(r.iter().map(|x| (x.title.as_str(), x.text.as_str())).collect::<Vec<_>>(), [(title.as_str(), "on its way")]);
    assert!(out.items().is_empty(), "nothing waits for it any more");
    let r = out.returned(); assert_eq!((r.len(), r[0].title.as_str(), r[0].text.as_str(), r[0].name.as_str()), (1, title.as_str(), "please look", "box"));
    let said: Vec<Value> = b.hub.store.range(from, b.hub.store.len()).unwrap().iter().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let of = |t: &str| said.iter().filter(|e| e["$"] == "ActivityLogged" && e["thread"] == t).map(|e| e["summary"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>();
    assert_eq!(of("here"), ["What was sent to box did not go: it is no longer linked."]);
    assert_eq!(of("mover"), ["The move to box was cancelled: it is no longer linked. This thread stays here."]);
}
fn hub_mirror_gone(hub: &Arc<Hub>, link: &str) -> bool { hub.mirrors().counts().iter().all(|(l, _, _)| l != link) }
/// A mirror on disk of a link the log revoked (an invite revoked, the machine unlinked elsewhere) is found to drop, once the table is read.
#[tokio::test] async fn far_the_mirror_of_a_revoked_link_is_gone() {
    let a = node("fa6", false).await; let (b, fs) = mirror("fb6").await;
    let link = linked(&a, &b).await;
    fs.store.take(&link, "e", 0, 1, &[crate::net::far::Item::of(&thread(1, "t"))]).unwrap();
    fs.store.take("pdeadbeefdeadbeef", "e", 0, 1, &[crate::net::far::Item::of(&thread(1, "t"))]).unwrap();
    assert_eq!(gone_links(&fs.store, &b.p), ["pdeadbeefdeadbeef"], "never linked here");
    b.hub.commit(&crate::net::start::unpeer_event(&link, 9)).await.unwrap(); settle().await;
    let mut g = gone_links(&fs.store, &b.p); g.sort(); let mut want = vec![link.clone(), "pdeadbeefdeadbeef".to_string()]; want.sort();
    assert_eq!(g, want);
}

// ---- a whole mirror given again (a start, a replay): folded beside the shown one, then put in its place ----
/// Holds `Mirrors::replace` of `link` where the new State is folded and not yet shown: (tells that it got there, lets it go on once).
fn hold_replace(link: &str) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
    let ((there, is_there), (go, may_go)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
    let (there, may_go) = (Mutex::new(there), Mutex::new(may_go));
    crate::mirror::AT.lock().unwrap().push((format!("replace {link}"), Arc::new(move || { let _ = there.lock().unwrap().send(()); let _ = may_go.lock().unwrap().recv(); })));
    (is_there, go)
}
async fn held(is_there: std::sync::mpsc::Receiver<()>) { tokio::task::spawn_blocking(move || is_there.recv_timeout(std::time::Duration::from_secs(20)).expect("the replay folds the mirror")).await.unwrap() }
fn titled(n: u64, id: &str, title: &str) -> Item { Item { n, c: json!({"$":"ThreadRenamed","id":id,"title":title,"at":n}) } }
fn mirrored(hub: &Arc<Hub>, link: &str) -> Value { hub.mirrors().with_link(link, |s| serde_json::to_value(s).unwrap()).unwrap_or_default() }
async fn with_a_mirror(tag: &str, link: &str) -> (Arc<Hub>, Arc<FarSync>, crate::plat::tmp::TempDir, Node) {
    let (hub, _, _, h) = spy_hub(tag, false).await;
    let b = node(&format!("n{tag}"), false).await;
    let store = FarStore::open(&h).unwrap(); hub.set_mirror_feed(Arc::new(Refeed(store.clone()))); hub.set_far(store.clone());
    let fs = FarSync::new(store, b.p.clone());
    fs.take(&hub, link, "e", 0, 2, vec![thread_item(1, "t"), titled(2, "t", "first")]).await.unwrap();
    (hub, fs, h, b)
}
/// Events that arrive while the mirror is folded again: in the State afterwards, once and in order, as when they come after it.
#[tokio::test] async fn far_an_event_during_a_replay_is_kept_once_and_in_order() {
    let late = || vec![titled(3, "t", "second"), thread_item(4, "u"), titled(5, "t", "third")];
    let (hub, fs, _h, _b) = with_a_mirror("late-a", "Llatea").await;
    hub.resync_presenter().await;
    fs.take(&hub, "Llatea", "e", 2, 5, late()).await.unwrap();
    let want = mirrored(&hub, "Llatea").to_string().replace("Llatea", "Llateb");
    let (hub, fs, _h, _b) = with_a_mirror("late-b", "Llateb").await;
    let (is_there, go) = hold_replace("Llateb");
    let replay = { let hub = hub.clone(); tokio::spawn(async move { hub.resync_presenter().await }) };
    held(is_there).await;
    assert_eq!(mirrored(&hub, "Llateb")["threads"]["Llateb~t"]["title"], "first", "the mirror shown before stays, and answers, until the new one is there");
    let take = { let (hub, fs) = (hub.clone(), fs.clone()); tokio::spawn(async move { fs.take(&hub, "Llateb", "e", 2, 5, late()).await.unwrap() }) };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    go.send(()).unwrap(); replay.await.unwrap(); take.await.unwrap();
    let got = mirrored(&hub, "Llateb");
    assert_eq!(got["threads"]["Llateb~t"]["title"], "third"); assert!(got["threads"]["Llateb~u"].is_object());
    assert_eq!(got, serde_json::from_str::<Value>(&want).unwrap());
}
/// The link is removed, or its history replaced, while its mirror is folded again: the late result does not bring the old rows back.
#[tokio::test] async fn far_a_link_removed_or_replaced_during_a_replay_does_not_come_back() {
    for (link, removed) in [("Lgone", true), ("Lother", false)] {
        let (hub, fs, _h, _b) = with_a_mirror(link, link).await;
        let (is_there, go) = hold_replace(link);
        let replay = { let hub = hub.clone(); tokio::spawn(async move { hub.resync_presenter().await }) };
        held(is_there).await;
        let change = { let (hub, fs) = (hub.clone(), fs.clone()); tokio::spawn(async move {
            if removed { forget_link(&hub, link, "").await } else { fs.take(&hub, link, "other", 0, 1, vec![thread_item(1, "u")]).await.unwrap(); }
        }) };
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        drop(go); replay.await.unwrap(); change.await.unwrap(); // (from here on nothing is held)
        if removed { assert!(hub_mirror_gone(&hub, link)) }
        else { let m = mirrored(&hub, link); assert!(m["threads"][format!("{link}~u")].is_object() && m["threads"][format!("{link}~t")].is_null(), "{m}") }
    }
}
/// A view drawn while the mirror is folded again is told to draw again once the new one is shown.
#[tokio::test] async fn far_a_view_drawn_before_the_new_mirror_is_drawn_again() {
    let (hub, _fs, _h, _b) = with_a_mirror("redraw", "Lredraw").await;
    let (is_there, go) = hold_replace("Lredraw");
    let replay = { let hub = hub.clone(); tokio::spawn(async move { hub.resync_presenter().await }) };
    held(is_there).await;
    let mut told = hub.changed.subscribe(); let before = hub.mirrors().state_gen();
    go.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop { let _ = told.recv().await; if hub.mirrors().state_gen() > before { break } } // (told after the exchange, not only before it)
    }).await.expect("the views are told");
    replay.await.unwrap();
}

// ---- what is stored is shown, wherever the one who waits for a batch is cut ----
/// The titles of the link's threads the views have, and whether the store holds more than that.
fn shown(hub: &Arc<Hub>, link: &str) -> Vec<String> {
    let mut v: Vec<String> = hub.mirrors().with_link(link, |s| s.threads.values().filter(|t| !t.deleted).map(|t| t.title.clone()).collect()).unwrap_or_default(); v.sort(); v
}
/// Polls `f` until it has waited `waits` times and drops it there. Whether it came to its end before.
async fn cut_at<T>(waits: usize, f: impl std::future::Future<Output = T>) -> bool {
    let (mut f, mut n) = (Box::pin(f), 0);
    std::future::poll_fn(move |cx| { if f.as_mut().poll(cx).is_ready() { return std::task::Poll::Ready(true) } n += 1; if n == waits { std::task::Poll::Ready(false) } else { std::task::Poll::Pending } }).await
}
/// A connection that ends cuts the one who waits for its batch, at any of its waits: the threads that are on the disk are in the views too, with
/// nothing more from that machine. For an ordinary batch, and for one of another history (which starts the mirror over).
#[tokio::test] async fn far_a_batch_whose_connection_ends_at_any_wait_is_shown_as_it_is_stored() {
    for (tag, epoch) in [("cutsame", "e"), ("cutother", "new")] {
        let link = format!("L{tag}"); let mut waits = 1;
        loop {
            let (hub, fs, _h, _b) = with_a_mirror(&format!("{tag}{waits}"), &link).await;
            let (since, items) = if epoch == "e" { (2, vec![thread_item(3, "u"), titled(4, "u", "late")]) } else { (0, vec![thread_item(1, "t"), titled(2, "t", "first"), thread_item(3, "u"), titled(4, "u", "late")]) };
            let done = cut_at(waits, fs.take(&hub, &link, epoch, since, 4, items)).await;
            // (the bound is only for the failing case: what was cut goes on by itself or never)
            for _ in 0..200 { if fs.store.head(&link) == 4 && shown(&hub, &link) == ["first", "late"] { break } tokio::time::sleep(std::time::Duration::from_millis(25)).await }
            assert_eq!((fs.store.head(&link), shown(&hub, &link)), (4, vec!["first".to_string(), "late".into()]), "{tag}: cut at wait {waits}: stored to 4, shown");
            if done { break }
            waits += 1; assert!(waits < 100);
        }
        assert!(waits > 1, "{tag}: it was cut at least once");
    }
}
/// The batch of a new connection waits for the old one's, which goes on after its connection ended while it had not even begun.
#[tokio::test] async fn far_the_next_connections_batch_comes_after_the_cut_one() {
    let (hub, fs, _h, _b) = with_a_mirror("cutnext", "Lcutnext").await;
    let gate = hub.mirror_gate().await;
    assert!(!cut_at(1, fs.take(&hub, "Lcutnext", "e", 2, 3, vec![titled(3, "t", "second")])).await);
    for _ in 0..20 { tokio::task::yield_now().await } // (it stands at the gate)
    let next = { let (hub, fs) = (hub.clone(), fs.clone()); tokio::spawn(async move { fs.take(&hub, "Lcutnext", "e", 3, 4, vec![titled(4, "t", "third")]).await.unwrap() }) };
    for _ in 0..20 { tokio::task::yield_now().await }
    drop(gate);
    assert!(!next.await.unwrap(), "no gap: the cut batch was taken before it");
    assert_eq!((fs.store.head("Lcutnext"), shown(&hub, "Lcutnext")), (4, vec!["third".to_string()]));
}
/// More on the disk than in the views, by whatever way: the next batch shows all of it, also an empty one (what a link that comes up asks for and gets).
/// Then batches are folded one by one again.
#[tokio::test] async fn far_what_is_on_the_disk_and_not_shown_is_shown_when_the_link_comes_up() {
    let (hub, _spy, order, h) = spy_hub("behind", false).await; let b = node("nbehind", false).await;
    let store = FarStore::open(&h).unwrap(); hub.set_mirror_feed(Arc::new(Refeed(store.clone())));
    let fs = FarSync::new(store.clone(), b.p.clone());
    fs.take(&hub, "Lb", "e", 0, 2, vec![thread_item(1, "t"), titled(2, "t", "first")]).await.unwrap(); assert!(!store.behind("Lb"));
    store.take("Lb", "e", 2, 4, &[thread_item(3, "u"), titled(4, "u", "late")]).unwrap();
    assert!(store.behind("Lb") && shown(&hub, "Lb") == ["first"]);
    let mut told = hub.changed.subscribe();
    assert!(!fs.take(&hub, "Lb", "e", 4, 4, vec![]).await.unwrap());
    assert_eq!(shown(&hub, "Lb"), ["first", "late"]); assert!(!store.behind("Lb")); assert!(told.try_recv().is_ok(), "the views draw again");
    order.lock().unwrap().clear();
    fs.take(&hub, "Lb", "e", 4, 5, vec![titled(5, "u", "later")]).await.unwrap();
    assert_eq!(*order.lock().unwrap(), ["changes:1"], "only the new event"); assert_eq!(shown(&hub, "Lb"), ["first", "later"]);
}
/// A batch that stood at the gate while its machine was removed does not make the mirror again.
#[tokio::test] async fn far_a_batch_of_a_machine_removed_meanwhile_is_not_taken() {
    let a = node("fgone1", false).await; let (b, fs) = mirror("fgone2").await; let link = linked(&a, &b).await;
    let gate = b.hub.mirror_gate().await;
    let late = { let (hub, fs, l) = (b.hub.clone(), fs.clone(), link.clone()); tokio::spawn(async move { fs.take(&hub, &l, "e", 0, 1, vec![thread_item(1, "t")]).await }) };
    for _ in 0..20 { tokio::task::yield_now().await }
    b.hub.commit(&crate::net::start::unpeer_event(&link, 9)).await.unwrap(); settle().await;
    drop(gate);
    assert!(late.await.unwrap().is_err()); assert!(fs.store.links().is_empty() && shown(&b.hub, &link).is_empty());
}
