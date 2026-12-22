//! Swarms across linked machines (bots/xswarm.rs): two real hubs (temp homes), each with its Bots and the stand-in for its agents, wired to each other
//! through an OwnerLink that calls the other's `far_received` as net/rpc.rs does. The wire can go down, deliver a request twice, or lose an answer.
use super::*;
use super::swarm::{hub_of, post, rides_to, Peers};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

struct XWire { to: std::sync::OnceLock<Arc<Bots>>, peer: String, up: AtomicBool, twice: AtomicBool, lose: AtomicUsize, sent: StdMutex<Vec<String>>, unlisted: AtomicBool, /** a post with this text is lost from every sync that carries it, until one carries a later post too */ drop: StdMutex<String> }
impl mail::owner::OwnerLink for XWire {
    fn post<'a>(&'a self, link: &'a str, body: String) -> Fut<'a, Option<(u16, String)>> {
        Box::pin(async move {
            if link != "L1" || !self.up.load(SeqCst) { return None }
            let o: Value = serde_json::from_str(&body).unwrap(); let (m, mut p) = (o["m"].as_str().unwrap().to_string(), o["p"].clone());
            if m == crate::bots::xswarm::SYNC { let want = self.drop.lock().unwrap().clone();
                if !want.is_empty() { if let Some(a) = p["posts"].as_array_mut() { if let Some(i) = a.iter().position(|e| e["text"] == want.as_str()) {
                    // (lost for good once a later post went along with it: the copy's last post is then the home's, with a gap before it)
                    let later = i + 1 < a.len(); a.remove(i); if later { self.drop.lock().unwrap().clear() } } } } }
            self.sent.lock().unwrap().push(m.clone());
            let to = self.to.get().unwrap();
            let r = to.far_received("L1", &m, &p).await;
            // the same request again (a retry whose first try got there): what the first answer was is what counts
            if self.twice.load(SeqCst) { let _ = to.far_received("L1", &m, &p).await; }
            // taken there, the answer lost on the way back
            if m == crate::bots::xswarm::POST && self.lose.load(SeqCst) > 0 { self.lose.fetch_sub(1, SeqCst); return None }
            Some(r)
        })
    }
    fn machines(&self) -> Vec<(String, String, String)> { if self.unlisted.load(SeqCst) { vec![] } else { vec![("L1".into(), self.peer.clone(), "http://x".into())] } }
}
struct Pair { ha: crate::hub::TestHub, a: Arc<Bots>, pa: Arc<Peers>, wa: Arc<XWire>, hb: crate::hub::TestHub, b: Arc<Bots>, pb: Arc<Peers>, wb: Arc<XWire> }
impl Pair {
    fn down(&self) { self.wa.up.store(false, SeqCst); self.wb.up.store(false, SeqCst) }
    fn up(&self) { self.wa.up.store(true, SeqCst); self.wb.up.store(true, SeqCst) }
}
async fn pair(tag: &str) -> Pair {
    let (ha, a, pa) = hub_of(&format!("x{tag}A")).await; let (hb, b, pb) = hub_of(&format!("x{tag}B")).await;
    let w = |peer: &str| Arc::new(XWire { to: Default::default(), peer: peer.into(), up: true.into(), twice: false.into(), lose: 0.into(), sent: Default::default(), unlisted: false.into(), drop: Default::default() });
    let (wa, wb) = (w("Desk"), w("Bench"));
    wa.to.set(b.clone()).ok(); wb.to.set(a.clone()).ok();
    a.set_owner_link(wa.clone()); b.set_owner_link(wb.clone());
    pa.fifo.store(true, SeqCst); pb.fifo.store(true, SeqCst);
    Pair { ha, a, pa, wa, hb, b, pb, wb }
}
/// A swarm started on A ("Bench") by its thread t-boss: `designer` on A, `critic` on B ("Desk"). (room, designer's thread on A, critic's thread on B)
async fn swarm(p: &Pair) -> (String, String, String) {
    let (ok, r) = p.a.tool_call("t-boss", "swarm_create", &json!({"topic":"debounce","goal":"pick a debounce","seed":"The encoder bounces.",
        "members":[{"provider":"claude","role":"designer"},{"provider":"codex","role":"critic","machine":"Desk"}]})).await;
    assert!(ok, "{r}");
    let room = r["room"].as_str().unwrap().to_string();
    assert_eq!(r["members"].as_array().unwrap().len(), 2, "{r}"); assert_eq!(r["members"][1]["machine"], "Desk");
    let des = p.pa.launched.lock().unwrap()[0]["_id"].as_str().unwrap().to_string();
    let crit = p.pb.launched.lock().unwrap()[0]["_id"].as_str().unwrap().to_string();
    assert_eq!(r["members"][1]["thread"], json!(format!("L1~{crit}")));
    until(&p.hb, |l| l.iter().any(|e| e["$"] == "RoomPosted" && e["room"] == room.as_str() && e["text"].as_str().unwrap_or("").starts_with("Swarm started"))).await;
    (room, des, crit)
}
fn ids(hub: &Arc<Hub>, room: &str) -> Vec<String> {
    let l = log(hub); let dead: Vec<&str> = l.iter().filter(|e| e["$"] == "RoomPostDeleted" && e["room"] == room).filter_map(|e| e["id"].as_str()).collect();
    l.iter().filter(|e| e["$"] == "RoomPosted" && e["room"] == room).filter_map(|e| e["id"].as_str()).filter(|i| !dead.contains(i)).map(str::to_string).collect()
}
/// both machines hold the same posts in the same order
async fn level(p: &Pair, room: &str) { for _ in 0..400 { if ids(&p.ha, room) == ids(&p.hb, room) { return } tokio::time::sleep(std::time::Duration::from_millis(25)).await } assert_eq!(ids(&p.ha, room), ids(&p.hb, room), "the two machines hold the same board") }
async fn board(hub: &Arc<Hub>, room: &str) -> Value { rpc(hub, "swarm.get", json!({"room":room})).await["result"].clone() }
fn member<'a>(b: &'a Value, name: &str) -> &'a Value { b["members"].as_array().unwrap().iter().find(|m| m["name"] == name).unwrap_or(&Value::Null) }
async fn wait_for(what: &str, f: impl Fn() -> bool) { for _ in 0..400 { if f() { return } tokio::time::sleep(std::time::Duration::from_millis(25)).await } panic!("timed out waiting for {what}") }

#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_swarm_with_a_member_on_another_machine_is_one_board_on_both_and_posts_travel_both_ways_once() {
    let p = pair("board").await; let (room, des, crit) = swarm(&p).await;
    // the member on the other machine was started there, with the brief, the room's tools and its place in a copy of the room
    let l = p.pb.launched.lock().unwrap()[0].clone();
    assert_eq!((l["title"].clone(), l["project"].clone(), l["report"].clone()), (json!("critic · debounce"), json!("p1"), json!(false)));
    assert!(l["prompt"].as_str().unwrap().contains("The encoder bounces.") && l["prompt"].as_str().unwrap().contains("critic on Desk"), "{}", l["prompt"]);
    { use crate::agents::mcp::ToolSet; assert!(tools::BotToolSet(p.b.clone()).list(&crit).iter().any(|d| d["name"] == "room_post"), "the member there lists the room tools"); }
    { let w = p.a.world().await; assert_eq!(w.room(&room).unwrap().threads(), vec![des.clone(), format!("L1~{crit}")], "the home lists the member elsewhere through its link"); }
    { let w = p.b.world().await; let r = w.room(&room).unwrap(); assert!(r.swarm() && r.threads() == vec![format!("L1~{des}"), crit.clone()], "the copy names each member its own way: {:?}", r.threads());
      assert_eq!(crate::bots::xswarm::home_of(&w, &room).as_deref(), Some("L1")); }
    // the home's member posts: the copy holds the same post, under the same id, and the member there hears it
    let (ok, p1) = post(&p.a, &des, json!({"room":room,"text":"Idea: a 5 ms integrator.","tags":["idea"]})).await; assert!(ok, "{p1}");
    level(&p, &room).await;
    wait_for("critic to hear the idea", || rides_to(&p.pb, &crit).iter().any(|r| r.contains("designer [idea]") && r.contains("5 ms integrator"))).await;
    assert!(rides_to(&p.pa, &des).is_empty(), "not its poster");
    // the member elsewhere answers: asked of the home, logged there once as that member, and back in the copy under the same id
    let (ok, p2) = post(&p.b, &crit, json!({"room":room,"text":"5 ms adds lag. @designer what is the worst-case bounce?","tags":["critique"],"reply":p1["post"]})).await; assert!(ok, "{p2}");
    assert_eq!(p2["mentioned"], json!([format!("thread:{des}")]), "a mention is resolved on the home: {p2}");
    level(&p, &room).await;
    let on_a = log(&p.ha).into_iter().find(|e| e["$"] == "RoomPosted" && e["id"] == p2["post"]).unwrap();
    assert_eq!((on_a["from"].clone(), on_a["thread"].clone(), on_a["reply"].clone()), (json!("critic"), json!(format!("L1~{crit}")), p1["post"].clone()));
    let on_b = log(&p.hb).into_iter().find(|e| e["$"] == "RoomPosted" && e["id"] == p2["post"]).unwrap();
    assert_eq!((on_b["thread"].clone(), on_b["mentions"].clone(), on_b["tags"].clone()), (json!(crit), json!([format!("thread:L1~{des}")]), json!(["critique"])), "the copy's post, in the copy's names");
    wait_for("designer to hear the critique", || rides_to(&p.pa, &des).iter().any(|r| r.contains("critic [critique]"))).await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(rides_to(&p.pb, &crit).iter().all(|r| !r.contains("5 ms adds lag")), "the poster never hears its own post back");
    assert_eq!(ids(&p.ha, &room).len(), 3, "the start, the idea, the critique: each once: {:?}", ids(&p.ha, &room));
    // each board says where the other's member runs, and each post where it came from
    let (ba, bb) = (board(&p.ha, &room).await, board(&p.hb, &room).await);
    assert_eq!((member(&ba, "critic")["machine"].clone(), member(&ba, "critic")["label"].clone(), member(&ba, "critic")["reach"].clone()), (json!("Desk"), json!("critic@Desk"), json!("live")));
    assert_eq!((member(&ba, "designer")["machine"].clone(), member(&ba, "designer")["label"].clone()), (json!(""), json!("designer")), "a member here has no badge");
    assert_eq!((member(&bb, "designer")["label"].clone(), member(&bb, "critic")["label"].clone()), (json!("designer@Bench"), json!("critic")));
    assert_eq!(ba["posts"][2]["label"], "critic@Desk"); assert_eq!(bb["posts"][1]["label"], "designer@Bench"); assert!(bb["posts"][2]["label"].is_null(), "its own member's post has none");
    assert_eq!((ba["room"]["sync"]["role"].clone(), ba["room"]["sync"]["machines"][0]["name"].clone(), ba["room"]["sync"]["state"].clone()), (json!("home"), json!("Desk"), json!("live")));
    assert_eq!((bb["room"]["sync"]["role"].clone(), bb["room"]["sync"]["home"]["name"].clone(), bb["room"]["sync"]["pending"].clone()), (json!("replica"), json!("Bench"), json!(0)));
    let rows = rpc(&p.hb, "swarm.list", json!({})).await["result"]["swarms"].clone();
    assert_eq!((rows[0]["home"].clone(), rows[0]["remote"].clone(), rows[0]["sync"].clone()), (json!("Bench"), json!(1), json!("live")), "{rows}");
    // a swarm with nobody elsewhere says nothing of machines
    let (_, solo) = p.a.tool_call("t-boss", "swarm_create", &json!({"topic":"solo","members":[{"provider":"claude"},{"provider":"codex"}]})).await;
    let bs = board(&p.ha, solo["room"].as_str().unwrap()).await; assert!(bs["room"]["sync"].is_null() && bs["members"][0]["machine"] == "" && bs["members"][0]["reach"].is_null(), "{bs}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn one_file_is_never_granted_to_two_machines_and_a_done_passes_it_on() {
    let p = pair("claim").await; let (room, des, crit) = swarm(&p).await;
    // both machines claim the same files at the same moment, twenty times over: the home arbitrates, exactly one holds each
    for i in 0..20 {
        let f = format!("src/f{i}.rs");
        let (x, y) = tokio::join!(post(&p.a, &des, json!({"room":room,"text":format!("mine {i}"),"tags":["claim"],"files":[f]})), post(&p.b, &crit, json!({"room":room,"text":format!("no, mine {i}"),"tags":["claim"],"files":[f]})));
        if !x.0 || !y.0 { break } // (the rate guard, after six posts each: the claims so far are what is checked)
        let held = [&x.1, &y.1].iter().filter(|a| a["claim"]["state"] == "held").count(); let waiting = [&x.1, &y.1].iter().filter(|a| a["claim"]["state"] == "waiting").count();
        assert_eq!((held, waiting), (1, 1), "file {i}: one holder, one waiter: {} / {}", x.1, y.1);
        let n = crate::bots::swarm::lock_for("/w", &f); let holder = p.pa.locks.lock().unwrap().get(&n).cloned().unwrap();
        assert_eq!(if x.1["claim"]["state"] == "held" { des.clone() } else { format!("L1~{crit}") }, holder, "the lock on the home is the holder's");
        assert!(p.pb.locks.lock().unwrap().is_empty(), "the other machine grants nothing itself");
    }
    // the person's word gives every member a fresh allowance (and this is a new exchange)
    assert_eq!(rpc(&p.ha, "swarm.post", json!({"room":room,"text":"Now the encoder itself."})).await["ok"], true);
    let (_, c1) = post(&p.a, &des, json!({"room":room,"text":"I'll write the state machine.","tags":["claim"],"files":["src/encoder.rs"]})).await; assert_eq!(c1["claim"]["state"], "held", "{c1}");
    let (_, c2) = post(&p.b, &crit, json!({"room":room,"text":"I'll add tests next to it.","tags":["claim"],"files":["src/encoder.rs","tests/encoder.rs"]})).await;
    assert_eq!(c2["claim"]["state"], "waiting", "{c2}"); assert!(c2["note"].as_str().unwrap().contains("src/encoder.rs (held by designer)") && c2["note"].as_str().unwrap().contains("don't edit"), "{c2}");
    level(&p, &room).await;
    // both boards show both claims, whose they are and from where, and who the waiting one waits for
    wait_for("the copy's claims", || futures_now(board(&p.hb, &room))["claims"].as_array().map_or(false, |a| a.iter().any(|c| c["post"] == c1["post"]) && a.iter().any(|c| c["post"] == c2["post"]))).await;
    let bb = board(&p.hb, &room).await; let cb = bb["claims"].as_array().unwrap().iter().find(|c| c["post"] == c2["post"]).unwrap();
    assert_eq!((cb["state"].clone(), cb["label"].clone(), cb["holder"].clone()), (json!("waiting"), json!("critic"), json!("designer@Bench")), "{bb}");
    let ba = board(&p.ha, &room).await; let ca = ba["claims"].as_array().unwrap().iter().find(|c| c["post"] == c2["post"]).unwrap();
    assert_eq!((ca["label"].clone(), ca["holder"].clone(), ca["reach"].clone()), (json!("critic@Desk"), json!("designer"), json!("live")));
    // done on the home: the lock passes to the member elsewhere, its claim reads held on both machines, and it is told at once
    let (_, d) = post(&p.a, &des, json!({"room":room,"text":"State machine done.","tags":["done"],"reply":c1["post"]})).await; assert_eq!(d["released"], json!([c1["post"]]));
    wait_for("the lock to pass", || p.pa.locks.lock().unwrap().get(&crate::bots::swarm::lock_for("/w", "src/encoder.rs")).map_or(false, |h| *h == format!("L1~{crit}"))).await;
    p.a.swarm_tick(now_s()).await; // (a real hub's LockChanged does this at once; the stand-in's locks write no event)
    wait_for("the grant to reach the member elsewhere", || rides_to(&p.pb, &crit).iter().any(|r| r.contains("is yours now") && r.contains("src/encoder.rs"))).await;
    let bb = board(&p.hb, &room).await; let enc: Vec<&Value> = bb["claims"].as_array().unwrap().iter().filter(|c| c["files"].as_array().map_or(false, |f| f.iter().any(|x| x == "src/encoder.rs"))).collect();
    assert_eq!(enc.len(), 1, "the finished claim is gone from the copy: {}", bb["claims"]); assert_eq!((enc[0]["post"].clone(), enc[0]["state"].clone()), (c2["post"].clone(), json!("held")));
    // the member elsewhere is done: its locks on the home are let go
    let (ok, d2) = post(&p.b, &crit, json!({"room":room,"text":"Tests pass.","tags":["done"],"reply":c2["post"]})).await; assert!(ok, "{d2}"); assert_eq!(d2["released"], json!([c2["post"]]));
    // (the claims of the first part stay as they were: the encoder's two files are what is looked at)
    wait_for("the encoder's locks to be free", || { let l = p.pa.locks.lock().unwrap(); !l.contains_key(&crate::bots::swarm::lock_for("/w", "src/encoder.rs")) && !l.contains_key(&crate::bots::swarm::lock_for("/w", "tests/encoder.rs")) }).await;
    let none = |b: Value| b["claims"].as_array().map_or(false, |a| !a.iter().any(|c| c["files"].as_array().map_or(false, |f| f.iter().any(|x| x == "src/encoder.rs"))));
    wait_for("no claim on the encoder on either board", || none(futures_now(board(&p.hb, &room))) && none(futures_now(board(&p.ha, &room)))).await;
    assert!(p.pb.locks.lock().unwrap().is_empty(), "the other machine never held a lock of its own");
    // a done lets the file go: the board does not say the claim lapsed (the lock went a moment before its record did)
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let said: Vec<String> = log(&p.ha).iter().filter(|e| e["$"] == "RoomPosted" && e["text"].as_str().map_or(false, |t| t.contains("lapsed"))).map(|e| e["text"].to_string()).collect();
    assert!(said.is_empty(), "{said:?}");
}
/// (a board, from a plain closure)
fn futures_now(f: impl std::future::Future<Output = Value>) -> Value { tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(f)) }

#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_request_that_comes_twice_or_whose_answer_is_lost_is_taken_once() {
    let p = pair("idem").await; let (room, des, crit) = swarm(&p).await;
    // every request delivered twice, both ways
    p.wa.twice.store(true, SeqCst); p.wb.twice.store(true, SeqCst);
    let (ok, _) = post(&p.a, &des, json!({"room":room,"text":"one from the home"})).await; assert!(ok);
    let (ok, x) = post(&p.b, &crit, json!({"room":room,"text":"one from the other machine","tags":["claim"],"files":["a.rs"]})).await; assert!(ok, "{x}"); assert_eq!(x["claim"]["state"], "held");
    level(&p, &room).await; tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    for h in [&p.ha, &p.hb] { let t: Vec<String> = log(h).iter().filter(|e| e["$"] == "RoomPosted" && e["room"] == room.as_str()).map(|e| e["text"].as_str().unwrap().to_string()).collect();
        assert_eq!(t.iter().filter(|x| x.contains("one from")).count(), 2, "each post once: {t:?}"); }
    assert_eq!(p.pb.launched.lock().unwrap().len(), 1, "a join that came twice started one thread");
    assert_eq!(board(&p.ha, &room).await["claims"].as_array().unwrap().len(), 1, "one claim, held once");
    p.wa.twice.store(false, SeqCst); p.wb.twice.store(false, SeqCst);
    // the home takes a post and its answer is lost: the member is told it waits, the same post goes again under the same id, and the home has it once
    p.wb.lose.store(1, SeqCst);
    let (ok, q) = post(&p.b, &crit, json!({"room":room,"text":"did this get through?"})).await; assert!(ok, "{q}"); assert_eq!(q["queued"], true, "{q}");
    level(&p, &room).await;
    wait_for("the outbox to empty", || futures_now(board(&p.hb, &room))["room"]["sync"]["pending"] == 0).await;
    for h in [&p.ha, &p.hb] { assert_eq!(log(h).iter().filter(|e| e["$"] == "RoomPosted" && e["text"] == "did this get through?").count(), 1, "logged once though it was sent twice") }
    assert_eq!(ids(&p.ha, &room), ids(&p.hb, &room));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_machine_that_is_away_misses_nothing_and_grants_nothing_and_both_are_level_when_it_is_back() {
    let p = pair("away").await; let (room, des, crit) = swarm(&p).await;
    let (_, held) = post(&p.a, &des, json!({"room":room,"text":"I take the driver.","tags":["claim"],"files":["src/driver.rs"]})).await; assert_eq!(held["claim"]["state"], "held");
    level(&p, &room).await;
    p.down();
    // the home goes on: its posts wait for the other machine
    for i in 0..3 { let (ok, x) = post(&p.a, &des, json!({"room":room,"text":format!("progress note {i} on the driver, step {}", i * 11)})).await; assert!(ok, "{x}") }
    // the other machine's member posts, and claims the file the home's member holds: nothing is granted there, both wait in its outbox, in order
    let (ok, q1) = post(&p.b, &crit, json!({"room":room,"text":"Reviewing the driver meanwhile."})).await; assert!(ok && q1["queued"] == true, "{q1}");
    assert!(q1["note"].as_str().unwrap().contains("Bench, this swarm's home, is away"), "{q1}");
    let (ok, q2) = post(&p.b, &crit, json!({"room":room,"text":"I'd take the driver too.","tags":["claim"],"files":["src/driver.rs"]})).await; assert!(ok, "{q2}");
    assert_eq!((q2["queued"].clone(), q2["claim"]["state"].clone()), (json!(true), json!("waiting")), "a claim is never granted without the home: {q2}");
    assert!(q2["note"].as_str().unwrap().contains("only it grants a claim") && q2["note"].as_str().unwrap().contains("Don't edit"), "{q2}");
    assert!(p.pb.locks.lock().unwrap().is_empty() && p.pa.locks.lock().unwrap().values().all(|h| *h == des), "no lock moved while they could not talk");
    // each board says so: the copy shows its own posts as waiting, the home shows the member's machine as not answering
    let bb = board(&p.hb, &room).await;
    assert_eq!((bb["room"]["sync"]["state"].clone(), bb["room"]["sync"]["pending"].clone()), (json!("reconnecting"), json!(2)), "{}", bb["room"]["sync"]);
    assert!(bb["room"]["sync"]["say"].as_str().unwrap().contains("Reconnecting to Bench"));
    let pend: Vec<&Value> = bb["posts"].as_array().unwrap().iter().filter(|x| x["pending"] == true).collect();
    assert_eq!(pend.iter().map(|x| x["text"].as_str().unwrap()).collect::<Vec<_>>(), ["Reviewing the driver meanwhile.", "I'd take the driver too."]); assert_eq!(pend[0]["pendingSay"], "Waiting for Bench");
    assert_eq!(member(&bb, "designer")["state"], "reconnecting");
    wait_for("the home to notice", || futures_now(board(&p.ha, &room))["room"]["sync"]["state"] == "reconnecting").await;
    let ba = board(&p.ha, &room).await; assert_eq!((member(&ba, "critic")["state"].clone(), member(&ba, "critic")["reach"].clone()), (json!("reconnecting"), json!("reconnecting")));
    assert!(member(&ba, "critic")["where"].as_str().unwrap().contains("on Desk · reconnecting"));
    assert_eq!(ids(&p.hb, &room).len() + 3, ids(&p.ha, &room).len(), "the copy is three posts behind, and knows nothing of its own two yet");
    // back: the home's posts arrive in order, the outbox goes in order, and the claim is arbitrated on the home: it waits for the designer
    p.up(); p.a.swarm_tick(now_s()).await; p.b.swarm_tick(now_s()).await;
    wait_for("the outbox to empty", || futures_now(board(&p.hb, &room))["room"]["sync"]["pending"] == 0).await;
    level(&p, &room).await;
    let texts: Vec<String> = log(&p.ha).iter().filter(|e| e["$"] == "RoomPosted" && e["room"] == room.as_str()).map(|e| e["text"].as_str().unwrap().to_string()).collect();
    let (i1, i2) = (texts.iter().position(|t| t == "Reviewing the driver meanwhile.").unwrap(), texts.iter().position(|t| t == "I'd take the driver too.").unwrap()); assert!(i1 < i2, "the outbox kept its order");
    wait_for("the queued claim's answer", || p.pb.notes.lock().unwrap().iter().any(|n| n.0 == crit && n.2.contains("waits") && n.2.contains("src/driver.rs (held by designer)"))).await;
    let ba = board(&p.ha, &room).await; assert_eq!(ba["room"]["sync"]["state"], "live");
    let cl = ba["claims"].as_array().unwrap(); assert_eq!(cl.len(), 2); assert_eq!(cl.iter().filter(|c| c["state"] == "held").count(), 1, "still one holder: {cl:?}");
    p.b.give_due(&room, u64::MAX).await; // (it heard the claim a moment ago, so what it missed would come as one batch a little later: asked for now)
    wait_for("the member elsewhere to hear what it missed", || rides_to(&p.pb, &crit).iter().any(|r| r.contains("progress note 0") && r.contains("progress note 2"))).await;
    assert_eq!(board(&p.hb, &room).await["posts"].as_array().unwrap().iter().filter(|x| x["pending"] == true).count(), 0);
    // a restart of the home loses its senders: the minute tick starts them again and the copy catches up
    p.down(); let (ok, _) = post(&p.a, &des, json!({"room":room,"text":"one more while away"})).await; assert!(ok);
    tokio::time::sleep(std::time::Duration::from_millis(100)).await; p.up(); p.a.swarm_tick(now_s()).await; level(&p, &room).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn the_guards_run_once_on_the_home_for_members_everywhere_and_the_person_steers_from_either_machine() {
    let p = pair("guard").await; let (room, des, crit) = swarm(&p).await;
    // the two machines repeat each other with no claim or done: the home's loop guard pauses the swarm, and the copy is paused with it
    let say = ["we should really just use the hall sensor instead of the encoder", "really we should just use the hall sensor instead of the encoder", "the hall sensor instead of the encoder is what we should use"];
    let mut paused = Value::Null;
    for i in 0..10 { let (ok, x) = if i % 2 == 0 { post(&p.a, &des, json!({"room":room,"text":say[i % 3],"tags":["critique"]})).await } else { post(&p.b, &crit, json!({"room":room,"text":say[i % 3],"tags":["critique"]})).await };
        assert!(ok, "post {i}: {x}"); if x["paused"].is_string() { paused = x; break } }
    assert_eq!(paused["paused"], "circular", "the loop is seen across machines: {paused}");
    until(&p.hb, |l| l.iter().rev().find(|e| e["$"] == "RoomSet" && e["id"] == room.as_str()).map_or(false, |e| e["state"] == "paused" && e["reason"] == "circular")).await;
    level(&p, &room).await;
    let bb = board(&p.hb, &room).await; assert!(bb["posts"].as_array().unwrap().iter().any(|x| x["guard"] == true && x["text"].as_str().unwrap().contains("circles")), "the guard's post is on the copy too");
    assert_eq!(bb["room"]["need"]["line"], "Paused: going in circles", "the copy asks the person the same thing: {}", bb["room"]["need"]);
    // paused: a post from the other machine is held by the home, and wakes nobody anywhere
    let (na, nb) = (p.pa.rides.lock().unwrap().len(), p.pb.rides.lock().unwrap().len());
    let (ok, h) = post(&p.b, &crit, json!({"room":room,"text":"still, the hall sensor"})).await; assert!(ok); assert_eq!(h["held"], true, "{h}");
    level(&p, &room).await; tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    assert_eq!((p.pa.rides.lock().unwrap().len(), p.pb.rides.lock().unwrap().len()), (na, nb), "nobody is woken while paused");
    // the rate guard counts a member wherever it runs: critic has posted six times since the start
    let mut slowed = Value::Null;
    for i in 0..4 { let (ok, x) = post(&p.b, &crit, json!({"room":room,"text":format!("and one more ({i})")})).await; if !ok { slowed = x; break } }
    assert!(slowed["error"].as_str().unwrap_or("").contains("slow down"), "the home's rate guard answers the member elsewhere: {slowed}");
    // the person posts on the OTHER machine's board: it goes to the home, resumes the swarm there, and every member on both machines hears it, with what was held
    let r = rpc(&p.hb, "swarm.post", json!({"room":room,"text":"No hall sensor: keep the encoder."})).await; assert_eq!(r["ok"], true, "{r}");
    until(&p.ha, |l| l.iter().rev().find(|e| e["$"] == "RoomSet" && e["id"] == room.as_str()).map_or(false, |e| e["state"] == "")).await;
    wait_for("both members to hear the person", || rides_to(&p.pa, &des).last().map_or(false, |r| r.contains("keep the encoder") && r.contains("still, the hall sensor")) && rides_to(&p.pb, &crit).last().map_or(false, |r| r.contains("keep the encoder"))).await;
    until(&p.hb, |l| l.iter().rev().find(|e| e["$"] == "RoomSet" && e["id"] == room.as_str()).map_or(false, |e| e["state"] == "")).await;
    // the person's controls on the copy act on the home
    assert_eq!(rpc(&p.hb, "swarm.act", json!({"room":room,"action":"pause"})).await["ok"], true);
    { let w = p.a.world().await; assert_eq!((w.room(&room).unwrap().state.as_str(), w.room(&room).unwrap().reason.as_str()), ("paused", "person")); }
    assert_eq!(rpc(&p.hb, "swarm.act", json!({"room":room,"action":"resume"})).await["ok"], true);
    // a member of the copy cannot control it
    let (ok, x) = p.b.tool_call(&crit, "swarm_control", &json!({"room":room,"action":"stop"})).await; assert!(!ok && x["error"].as_str().unwrap().contains("runs on Bench"), "{x}");
    // while the home is away the copy's controls say so, and change nothing
    p.down(); let r = rpc(&p.hb, "swarm.act", json!({"room":room,"action":"stop"})).await; assert_eq!(r["ok"], false); assert!(r["error"].as_str().unwrap().contains("Bench is away"), "{r}"); p.up();
    // the synthesis, from the member elsewhere: the swarm ends on the home, the copy ends with it, both members are told, the starter hears
    let (ok, s) = post(&p.b, &crit, json!({"room":room,"text":"Synthesis: keep the encoder, state machine debounce.","tags":["synthesis"]})).await; assert!(ok, "{s}");
    { let w = p.a.world().await; assert_eq!(w.room(&room).unwrap().state, "done"); }
    until(&p.hb, |l| l.iter().rev().find(|e| e["$"] == "RoomSet" && e["id"] == room.as_str()).map_or(false, |e| e["state"] == "done")).await;
    wait_for("the members to be told it is over", || p.pb.notes.lock().unwrap().iter().any(|n| n.0 == crit && n.2.contains("The swarm is done: critic posted the synthesis")) && p.pa.notes.lock().unwrap().iter().any(|n| n.0 == des && n.2.contains("The swarm is done"))).await;
    wait_for("the starter to hear", || p.pa.got.lock().unwrap().iter().any(|(t, x)| t == "t-boss" && x.contains("keep the encoder, state machine debounce"))).await;
    let (ok, x) = post(&p.b, &crit, json!({"room":room,"text":"one more thing"})).await; assert!(!ok && x["error"].as_str().unwrap().contains("is over"), "{x}");
    level(&p, &room).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn the_idle_guard_waits_for_a_machine_it_cannot_ask_but_not_for_ever_and_the_budget_counts_every_machine() {
    let p = pair("idle").await; let (room, _des, crit) = swarm(&p).await;
    let idle = crate::bots::gate::LIMITS.idle;
    // the member elsewhere is at work: its machine says so, and the home's idle guard does not fire though its own member is idle
    p.pb.turn.lock().unwrap().insert(crit.clone(), "running".into());
    p.b.swarm_tick(now_s()).await;
    wait_for("the home to know critic works", || futures_now(board(&p.ha, &room))["members"][1]["state"] == "working").await;
    p.a.swarm_tick(now_s() + idle + 1).await;
    { let w = p.a.world().await; assert_eq!(w.room(&room).unwrap().state, "", "a member working on another machine keeps the swarm going"); }
    // that machine stops answering while its member was working: not known to be idle, so no pause for the first ten minutes out of reach
    p.down(); p.a.swarm_tick(now_s()).await;
    wait_for("the home to notice", || futures_now(board(&p.ha, &room))["room"]["sync"]["state"] != "live").await;
    p.a.swarm_tick(now_s() + idle / 2).await;
    { let w = p.a.world().await; assert_eq!(w.room(&room).unwrap().state, "", "out of reach is not idle: no pause on a blip"); }
    // out of reach as long as the guard waits: the swarm pauses, and the pause names the member and its machine
    p.a.swarm_tick(now_s() + idle + 5).await;
    { let w = p.a.world().await; let r = w.room(&room).unwrap(); assert_eq!((r.state.as_str(), r.reason.as_str()), ("paused", "idle")); }
    let ba = board(&p.ha, &room).await; let g = ba["posts"].as_array().unwrap().iter().rev().find(|x| x["guard"] == true).unwrap()["text"].as_str().unwrap().to_string();
    assert!(g.contains("Paused: every member has been idle") && g.contains("Out of reach: critic@Desk (Desk out of reach"), "{g}");
    // back: resumed by the person; the copy caught up with the pause and the resume
    p.up(); assert_eq!(rpc(&p.ha, "swarm.act", json!({"room":room,"action":"resume"})).await["ok"], true); level(&p, &room).await;
    // the budget: a turn and its tokens on the other machine count on the home
    for e in [json!({"$":"TurnChanged","thread":crit,"state":"running","at":now_s()}), json!({"$":"TurnUsage","thread":crit,"input":900,"output":100,"cwrite":0,"reasoning":0,"at":now_s()})] { p.hb.commit(&e).await.unwrap(); }
    p.b.swarm_tick(now_s()).await;
    wait_for("the home to count the other machine's usage", || { let u = futures_now(board(&p.ha, &room))["room"]["used"].clone(); u["turns"].as_u64().unwrap_or(0) >= 1 && u["tokens"].as_u64().unwrap_or(0) >= 1000 }).await;
    assert_eq!(rpc(&p.ha, "swarm.act", json!({"room":room,"action":"budget","budget":{"tokens":1000}})).await["ok"], true);
    p.a.swarm_tick(now_s()).await;
    { let w = p.a.world().await; let r = w.room(&room).unwrap(); assert_eq!((r.state.as_str(), r.reason.as_str()), ("paused", "budget"), "tokens used on the other machine reach the budget"); }
    wait_for("the copy to show the home's count", || futures_now(board(&p.hb, &room))["room"]["used"]["tokens"].as_u64().unwrap_or(0) >= 1000).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn members_elsewhere_join_and_leave_a_wrong_machine_is_refused_plainly_and_a_deleted_post_goes_from_the_copy() {
    let p = pair("join").await;
    // no such machine: nothing is made
    let (ok, r) = p.a.tool_call("t-boss", "swarm_create", &json!({"topic":"x","members":[{"provider":"claude"},{"provider":"codex","machine":"Attic"}]})).await;
    assert!(!ok && r["error"] == "no linked machine is called \"Attic\" (linked: Desk)", "{r}");
    assert!(log(&p.ha).iter().all(|e| e["$"] != "RoomSet"), "refused before anything was made");
    // a machine that is away: the swarm starts with the members that did, and says who did not
    p.down();
    let (ok, r) = p.a.tool_call("t-boss", "swarm_create", &json!({"topic":"half","members":[{"provider":"claude","role":"designer"},{"provider":"codex","role":"critic","machine":"Desk"}]})).await;
    assert!(ok, "{r}"); assert!(r["failed"][0].as_str().unwrap().starts_with("critic@Desk: Desk is away"), "{r}");
    let room = r["room"].as_str().unwrap().to_string(); p.up();
    // added later by the person, by machine name: it starts there with the joining brief, and hears only what comes after
    let des = p.pa.launched.lock().unwrap().last().unwrap()["_id"].as_str().unwrap().to_string();
    post(&p.a, &des, json!({"room":room,"text":"first sketch"})).await;
    let a = rpc(&p.ha, "swarm.act", json!({"room":room,"action":"add","provider":"codex","role":"critic","machine":"desk"})).await; assert_eq!(a["ok"], true, "{a}");
    assert_eq!(a["result"]["machine"], "Desk"); let crit = p.pb.launched.lock().unwrap()[0]["_id"].as_str().unwrap().to_string();
    assert!(p.pb.launched.lock().unwrap()[0]["prompt"].as_str().unwrap().contains("room_read") && p.pb.launched.lock().unwrap()[0]["prompt"].as_str().unwrap().contains("you run on Desk"));
    level(&p, &room).await;
    assert!(log(&p.ha).iter().any(|e| e["$"] == "RoomPosted" && e["text"] == "critic@Desk joined the swarm (added by the person)."));
    post(&p.a, &des, json!({"room":room,"text":"second sketch, with @critic please"})).await;
    wait_for("critic to hear the second sketch", || !rides_to(&p.pb, &crit).is_empty()).await;
    let c = rides_to(&p.pb, &crit); assert!(c[0].contains("second sketch") && !c[0].contains("first sketch"), "{}", c[0]);
    assert_eq!(board(&p.hb, &room).await["posts"].as_array().unwrap().iter().filter(|x| x["text"] == "first sketch").count(), 1, "the board before it joined is there to read");
    // the person deletes a post on the home: the copy loses it too
    let dead = log(&p.ha).iter().find(|e| e["$"] == "RoomPosted" && e["text"] == "first sketch").unwrap()["id"].as_str().unwrap().to_string();
    p.ha.commit(&json!({"$":"RoomPostDeleted","room":room,"id":dead,"at":now_s()})).await.unwrap();
    until(&p.hb, |l| l.iter().any(|e| e["$"] == "RoomPostDeleted" && e["id"] == dead.as_str())).await; level(&p, &room).await;
    // a claim of the member elsewhere, then the member is removed: its lock on the home goes, its machine's copy goes, and it is told
    let (_, c1) = post(&p.b, &crit, json!({"room":room,"text":"mine","tags":["claim"],"files":["x.rs"]})).await; assert_eq!(c1["claim"]["state"], "held", "{c1}");
    let rm = rpc(&p.ha, "swarm.act", json!({"room":room,"action":"remove","member":"critic"})).await; assert_eq!(rm["ok"], true, "{rm}");
    wait_for("its lock to go", || p.pa.locks.lock().unwrap().is_empty()).await;
    until(&p.hb, |l| l.iter().any(|e| e["$"] == "RoomDeleted" && e["id"] == room.as_str())).await;
    wait_for("it to be told", || p.pb.notes.lock().unwrap().iter().any(|n| n.0 == crit && n.2.contains("no longer in this swarm"))).await;
    let (ok, x) = post(&p.b, &crit, json!({"room":room,"text":"am I still here?"})).await; assert!(!ok, "{x}");
    { let w = p.a.world().await; assert_eq!(w.room(&room).unwrap().threads(), vec![des.clone()]); }
    // the machines a member can be added on, for the pickers
    assert_eq!(p.a.x_machines(now_s())[0]["name"], "Desk");
}

/// A board nobody posts to still has to say the other machine went away: its mark (what open boards are drawn again by) moves with the machine.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_quiet_boards_mark_moves_when_the_other_machine_goes_away_and_comes_back() {
    let p = pair("marks").await; let (room, _des, _crit) = swarm(&p).await;
    assert_eq!(board(&p.ha, &room).await["room"]["sync"]["state"], "live");
    let live = p.a.x_marks().await; assert!(live[&room].starts_with("live|"), "{live:?}");
    assert_eq!(p.a.x_marks().await, live, "a mark holds still while nothing moves");
    p.down(); p.a.swarm_tick(now_s()).await;
    let mark = || futures_now(async { json!(p.a.x_marks().await[&room]) }).as_str().unwrap_or("").to_string();
    wait_for("the home's mark to move", || mark() != live[&room]).await;
    assert!(!p.a.x_marks().await[&room].starts_with("live|"));
    p.up(); p.a.swarm_tick(now_s()).await;
    wait_for("the mark to say live again", || mark().starts_with("live|")).await;
}
/// The machine finder stops listing a machine that has been away a while (net/rpc.rs `machines_of`): the board goes on naming it, and the
/// add-member picker goes on showing it, as one that does not answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_machine_away_long_enough_to_leave_the_machine_list_keeps_its_name_on_the_board() {
    let p = pair("named").await; let (room, des, _crit) = swarm(&p).await;
    assert_eq!(member(&board(&p.ha, &room).await, "critic")["machine"], "Desk");
    p.down(); p.a.swarm_tick(now_s()).await;
    wait_for("the home to notice", || futures_now(board(&p.ha, &room))["room"]["sync"]["state"] != "live").await;
    p.wa.unlisted.store(true, SeqCst);
    let (ok, x) = post(&p.a, &des, json!({"room":room,"text":"still here, Desk is not"})).await; assert!(ok, "{x}");
    let b = board(&p.ha, &room).await;
    assert_eq!(member(&b, "critic")["machine"], "Desk", "{}", b["members"]);
    assert_eq!(b["room"]["sync"]["machines"][0]["name"], "Desk", "{}", b["room"]["sync"]);
    assert!(!b["room"]["sync"].to_string().contains("L1 is") && !b["members"].to_string().contains("@L1"), "no link id where a name belongs: {} {}", b["room"]["sync"], b["members"]);
    let ms = p.a.x_machines(now_s());
    assert_eq!((ms.len(), ms[0]["name"].clone(), ms[0]["link"].clone()), (1, json!("Desk"), json!("L1")), "{ms:?}"); assert_ne!(ms[0]["state"], "live", "{ms:?}");
    // adding a member there is refused for what is true: it is away (not "no machine is linked")
    let r = rpc(&p.ha, "swarm.act", json!({"room":room,"action":"add","provider":"claude","role":"late","machine":"Desk"})).await;
    assert_eq!(r["ok"], false, "{r}"); let why = r["error"].as_str().unwrap_or(""); assert!(why.contains("Desk") && why.contains("away") && !why.contains("no machine is linked"), "{r}");
    // the name is kept for a restart while it is away
    wait_for("the name to be kept", || futures_now(async { json!(p.a.world().await.setting("room.xname.L1", "")) }) == json!("Desk")).await;
    // back and listed again: one row, live
    p.wa.unlisted.store(false, SeqCst); p.up(); p.a.swarm_tick(now_s()).await; level(&p, &room).await;
    wait_for("the home to hear it again", || p.a.x_machines(now_s()).iter().all(|m| m["state"] == "live")).await;
    assert_eq!(p.a.x_machines(now_s()).len(), 1);
}

/// A copy that lacks a post in the middle of the board (its last post is the home's, so nothing more is owed it by position) names it when the
/// ids are compared, and the home sends the board again: the gap is filled.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_copy_that_lacks_a_post_in_the_middle_is_sent_it_again() {
    let p = pair("gap").await; let (room, des, _crit) = swarm(&p).await;
    let mid = "second of three, on the debounce timer";
    // the middle post is lost on the way (once): the copy takes the ones around it
    *p.wa.drop.lock().unwrap() = mid.to_string();
    for t in ["first of three, about the encoder", mid, "third of three, the test plan"] { let (ok, x) = post(&p.a, &des, json!({"room":room,"text":t})).await; assert!(ok, "{x}") }
    wait_for("the post to be lost on the way", || p.wa.drop.lock().unwrap().is_empty()).await;
    let set = |h: &Arc<Hub>| { let mut v = ids(h, &room); v.sort(); v };
    for _ in 0..40 { if set(&p.ha) == set(&p.hb) { break } p.a.swarm_tick(now_s()).await; tokio::time::sleep(std::time::Duration::from_millis(100)).await }
    assert_eq!(set(&p.ha), set(&p.hb), "the copy holds every post the home does");
    assert_eq!(board(&p.hb, &room).await["posts"].as_array().unwrap().iter().filter(|x| x["text"] == mid).count(), 1);
}

#[tokio::test(flavor = "multi_thread",worker_threads = 4)]
async fn room_images_cross_the_link_before_the_peers_are_steered() {
    use crate::agents::inputs;
    let p=pair("images").await;
    let (room,des,crit)=swarm(&p).await;
    let mut png=b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01".to_vec();
    png.resize(310_000,0);
    let img=json!({"name":"shot.png","mime":"image/png","data":inputs::b64(&png)});
    for (hub,caption) in [(&p.ha,""),(&p.hb,"caption")] {
        let paused=rpc(&p.ha,"swarm.act",json!({"room":room,"action":"pause"})).await;
        assert_eq!(paused["ok"],true,"{paused}");
        let res=rpc(hub,"swarm.post",json!({"room":room,"text":caption,"attachments":[img]})).await;
        assert_eq!(res["ok"],true,"{res}");
        level(&p,&room).await;
        for (hub,peers,th) in [(&p.ha,&p.pa,&des),(&p.hb,&p.pb,&crit)] {
            let b=board(hub,&room).await;
            assert_eq!(b["room"]["state"],"active");
            let post=b["posts"].as_array().unwrap().iter().rev().find(|e|e["attachments"].is_array()).unwrap();
            assert_eq!(post["text"],caption);
            let path=post["images"][0].as_str().unwrap();
            assert!(std::path::Path::new(path).starts_with(&hub.cfg.home));
            assert_eq!(std::fs::read(path).unwrap(),png);
            wait_for("member receives local image",||rides_to(peers,th).iter().any(|n| n.contains(caption) && inputs::att_paths(n).contains(&path.to_owned()))).await;
            assert!(crate::files::imgroutes::find_snapshot(hub,None,post["id"].as_str().unwrap(),path).await.is_some());
        }
    }
}
