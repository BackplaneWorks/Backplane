//! The memory tree against a real Hub on a temp home, with a stand-in compactor (no model, no network): building and merging, the
//! view's bound, zoom down to a message, the view's prefix between turns (the provider's cache), and a restart.
use super::*;
use crate::{api::Fut, hub::{Cfg, Hub}, presenter::Canned};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

const BOT: &str = "b1"; const TH: &str = "tb1";

/// The stand-in compactor: one dated extract per task.
/// `skip`: the calls it answers with nothing (an outage); `drop_last`: it leaves out the last task of each answer.
#[derive(Default)] struct StandIn { calls: AtomicUsize, skip: AtomicUsize, drop_last: bool }
impl Writer for StandIn {
    fn write<'a>(&'a self, _thread: &'a str, system: &'a str, input: &'a str) -> Fut<'a, Result<String, String>> {
        Box::pin(async move {
            assert_eq!(system, SYSTEM);
            self.calls.fetch_add(1, Relaxed);
            if self.skip.load(Relaxed) > 0 { self.skip.fetch_sub(1, Relaxed); return Err("no login can take it".into()) }
            let mut out = vec![];
            for t in input.split("<task id=\"").skip(1) {
                let (id, rest) = t.split_once('"').unwrap();
                let body = rest.split_once("\">\n").unwrap().1.split("\n</task>").next().unwrap();
                let (l,i) = id.split_once('/').unwrap();
                let part = (l.parse().unwrap(), i.parse().unwrap());
                let answer = compact::extract(part, body).expect("grounded stand-in");
                out.push(format!("{id}|{answer}"));
            }
            assert!(out.len() <= BATCH);
            assert!(out.iter().all(|s| s.split_once('/').unwrap().0 == out[0].split_once('/').unwrap().0));
            if self.drop_last { out.pop(); }
            Ok(out.join("\n"))
        })
    }
}
struct NoInbox;
impl super::super::rpc::Inbox for NoInbox {
    fn deliver<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str, _: Option<(String, String, String)>) -> Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
    fn stop<'a>(&'a self, _: &'a str) -> Fut<'a, ()> { Box::pin(async {}) }
    fn ride<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
    fn note<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
}

/// Message i of the stand-in conversation: the person and the bot in turn, a tool call now and then, every 7th long.
fn text(i: usize) -> String { if i % 7 == 3 { format!("long{i} ") .repeat(200) } else { format!("message {i} about item-{i}") } }
fn msg(i: usize) -> String {
    json!({"$":"MessagePosted","thread":TH,"msg":format!("m{i}"),"role":if i % 2 == 0 { "user" } else { "assistant" },"text":text(i),"at":1700000000 + i}).to_string()
}
fn base(n: usize) -> String {
    let mut s = format!("{}\n{}\n", json!({"$":"ThreadCreated","id":TH,"project":"","title":"Bub","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000000}), json!({"$":"BotSet","id":BOT,"name":"Bub","thread":TH,"look":0,"persona":"","at":1700000000}));
    // the flag (off by default) on
    s += &json!({"$":"SettingSet","key":"recall.bots","value":"on","at":1700000000}).to_string(); s.push('\n');
    // rows that are no message of the conversation: never in the tree
    s += &json!({"$":"ActivityLogged","thread":TH,"act":"x","tone":"info","kind":"note","summary":"not a message","at":1700000000}).to_string(); s.push('\n');
    for i in 0..n {
        if i % 5 == 4 { s += &json!({"$":"ActivityLogged","thread":TH,"act":format!("a{i}"),"tone":"tool","kind":"tool","summary":"Bash: ls","at":1700000000+i}).to_string(); s.push('\n'); }
        s += &msg(i); s.push('\n') }
    s
}
struct Rig { hub: Arc<Hub>, bots: Arc<Bots>, rc: Arc<Recall>, w: Arc<StandIn>, home: crate::plat::tmp::TempDir }
async fn rig_in(home: crate::plat::tmp::TempDir, w: StandIn) -> Rig {
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let bots = Bots::start_with(hub.clone(), Arc::new(NoInbox)).await;
    let w = Arc::new(w); let rc = Recall::new(&bots, w.clone());
    Rig { hub, bots, rc, w, home }
}
async fn rig(name: &str, n: usize, w: StandIn) -> Rig {
    let home = crate::plat::tmp::dir(&format!("recall-{name}")); std::fs::write(home.join("events.jsonl"), base(n)).unwrap();
    rig_in(home, w).await
}
impl Rig {
    async fn build(&self) -> usize { let mut n = 0; loop { let k = self.rc.round().await; if k == 0 { return n } n += k } }
    async fn add(&self, from: usize, to: usize) { let ev: Vec<Value> = (from..to).map(|i| serde_json::from_str(&msg(i)).unwrap()).collect(); self.hub.commit_many(&ev).await.unwrap(); }
    async fn kept(&self) -> Kept { self.bots.world().await.recall_v2.get(TH).cloned().unwrap_or_default() }
    fn log(&self) -> Vec<Value> { self.hub.store.range(0, usize::MAX).unwrap().iter().filter_map(|l| serde_json::from_str(l).ok()).collect() }
}

#[tokio::test(flavor = "multi_thread")] async fn with_the_flag_off_by_default_nothing_runs() {
    let home = crate::plat::tmp::dir("recall-flag"); std::fs::write(home.join("events.jsonl"), base(20).replace("\"value\":\"on\"", "\"value\":\"x\"")).unwrap();
    let r = rig_in(home, StandIn::default()).await;
    assert!(!r.rc.on(TH)); assert_eq!(r.rc.round().await, 0); assert_eq!(r.w.calls.load(Relaxed), 0, "no compactor call");
    use crate::agents::mcp::ToolSet; assert!(Tools(r.rc.clone()).list(TH).is_empty());
    r.hub.commit_many(&[json!({"$":"SettingSet","key":"recall.thread.t9","value":"on","at":2})]).await.unwrap();
    let _ = r.bots.world().await; assert!(!r.rc.on("t9"), "a thread's own switch needs the flag too");
    r.hub.commit_many(&[json!({"$":"SettingSet","key":"recall.bots","value":"on","at":3})]).await.unwrap();
    let _ = r.bots.world().await; assert!(r.rc.on(TH) && r.rc.on("t9"));
}

#[tokio::test(flavor = "multi_thread")] async fn with_the_flag_on_every_bot_thread_is_on_unless_its_settings_turn_it_off() {
    let r = rig("on", 3, StandIn::default()).await;
    assert!(r.rc.on(TH));
    r.hub.commit_many(&[json!({"$":"SettingSet","key":"recall.bot.b1","value":"off","at":1})]).await.unwrap();
    let _ = r.bots.world().await; assert!(!r.rc.on(TH));
    r.hub.commit_many(&[json!({"$":"SettingSet","key":"recall.bot.b1","value":"on","at":2}), json!({"$":"SettingSet","key":"recall.thread.t9","value":"on","at":2})]).await.unwrap();
    let _ = r.bots.world().await; assert!(r.rc.on(TH) && r.rc.on("t9") && !r.rc.on("t8"));
    use crate::agents::mcp::ToolSet; let tools = Tools(r.rc.clone());
    assert_eq!(tools.list(TH)[0]["name"], "memory_zoom"); assert!(tools.list("t8").is_empty());
}

#[tokio::test(flavor = "multi_thread")] async fn the_compactor_builds_every_leaf_and_merge_and_nothing_twice() {
    let r = rig("build", 40, StandIn::default()).await;
    let leaves = r.rc.leaves(TH).await; assert_eq!(leaves.len(), 40, "the info row is no message");
    let written = r.build().await;
    let kept = r.kept().await;
    // every node of the tree over 40 messages: long leaves (every 7th from 3) and all 8+4+2+1 merges under the roots 32 and 8
    let long = (0..40).filter(|i| i % 7 == 3).count();
    assert_eq!(written, long + (16 + 8 + 4 + 2 + 1) + (4 + 2 + 1), "{written}");
    assert_eq!(tree::roots(40), vec![(5, 0), (3, 4)]);
    for p in tree::roots(40) { assert!(kept.at(p).is_some(), "root {p:?}") }
    let noted: Vec<Value> = r.log().into_iter().filter(|e| e["$"] == "RecallNotedV2").flat_map(|e| e["nodes"].as_array().unwrap().clone()).collect();
    let mut ids: Vec<String> = noted.iter().map(|n| format!("{}/{}", n[0], n[1])).collect(); let k = ids.len(); ids.sort(); ids.dedup(); assert_eq!(ids.len(), k, "no node written twice");
    // a merge reads its two halves, oldest first; a long leaf its message
    let reader = Reader::new(&r.hub.store, &kept, &leaves);
    assert!(reader.line((1, 0)).unwrap().starts_with("[11/14–11/14] user: message 0"), "{:?}", reader.line((1, 0)));
    assert!(reader.line((0, 3)).unwrap().starts_with("you: long3"));
    assert!(r.w.calls.load(Relaxed) < written, "several lines a call");
}

#[tokio::test(flavor = "multi_thread")] async fn outages_hold_the_thread_and_repeated_invalid_answers_never_persist_raw_sources() {
    let r = rig("fail", 8, StandIn { skip: AtomicUsize::new(1), ..Default::default() }).await;
    // The stand-in fails exactly one call. With two jobs a concurrent
    // successful call would correctly clear the hold.
    r.hub.commit_many(&[json!({"$":"SettingSet","key":"recall.jobs","value":"1","at":1700000000})]).await.unwrap();
    assert_eq!(r.rc.round().await, 0, "the outage writes nothing");
    assert_eq!(r.rc.round().await, 0, "and the thread waits");
    assert!(r.kept().await.written() == 0);
    let r = rig("drop", 4, StandIn { drop_last: true, ..Default::default() }).await;
    r.build().await;
    assert!(r.rc.deferred.lock().unwrap().contains_key(&(TH.to_owned(),(0,3))));
    let kept = r.kept().await;
    assert!(kept.at((0,3)).is_none() && kept.at((2,0)).is_none());
    assert!(r.rc.stats(TH).await.2 > 0);
    assert!(!r.rc.view(TH).await.contains("0+2|0+1|"));
}

/// Wider short message (~280 B, still < NODE=512) for 128 KB view-bound tests so crossing HIGH takes ~1000 messages instead of 5000.
fn msg_wide(i: usize) -> String {
    let t = if i % 7 == 3 { format!("long{i} ").repeat(200) } else { format!("message {i} about item-{i} {}", "detail ".repeat(35)) };
    json!({"$":"MessagePosted","thread":TH,"msg":format!("m{i}"),"role":if i % 2 == 0 { "user" } else { "assistant" },"text":t,"at":1700000000 + i}).to_string()
}
fn base_wide(n: usize) -> String {
    let mut s = base(0);
    s += &json!({"$":"SettingSet","key":"recall.jobs","value":"8","at":1700000000}).to_string(); s.push('\n');
    for i in 0..n { s += &msg_wide(i); s.push('\n') }
    s
}

#[tokio::test(flavor = "multi_thread")] async fn the_view_stays_under_128_kb_and_keeps_the_newest_messages_whole() {
    let home = crate::plat::tmp::dir("recall-big"); std::fs::write(home.join("events.jsonl"), base_wide(1600)).unwrap();
    let r = rig_in(home, StandIn::default()).await;
    // before the compactor: the backlog is cut to the newest lines, said once
    let v0 = r.rc.view(TH).await;
    assert!(v0.len() <= HIGH + tree::DOC.len() + 200, "{}", v0.len());
    assert!(v0.contains("older lines are left out") && v0.contains("1597+1|you: message 1597") && v0.contains("1599+1|you: long1599"), "{}", &v0[v0.len() - 300..]);
    r.build().await;
    let v = r.rc.view(TH).await;
    assert!(v.len() <= HIGH + tree::DOC.len() + 200, "{}", v.len());
    assert!(!v.contains("left out"), "merged lines cover all of it");
    assert!(v.contains("\n0+") , "the view starts at the first message");
    assert!(v.contains("1597+1|you: message 1597") && v.contains("1599+1|you: long1599"), "the newest are their own lines");
    // a batch merged it to about half and kept that
    assert!(r.log().iter().any(|e| e["$"] == "RecallViewV2" && e["thread"] == TH));
    assert!(v.len() <= tree::DOC.len() + HIGH / 2 + 64, "merged to half: {}", v.len());
    // the oldest lines cover the most
    let first: u64 = v.split("<chat>\n").nth(1).unwrap().split('|').next().unwrap().split('+').nth(1).unwrap().parse().unwrap();
    assert!(first >= 16, "{first}");
}

#[tokio::test(flavor = "multi_thread")] async fn zoom_opens_lines_down_to_the_original_message() {
    let r = rig("zoom", 300, StandIn::default()).await; r.build().await;
    let target = 136usize; // a long one (136 % 7 == 3)
    // from the root over it down, always into the half that holds it
    let mut p = *tree::roots(300).iter().find(|p| { let (a, b) = tree::span(**p); a <= target as u64 && target as u64 <= b }).unwrap();
    while p.0 > 0 {
        let z = r.rc.zoom(TH, p.1 << p.0, 1 << p.0, 0).await;
        let ls: Vec<&str> = z.lines().collect(); assert_eq!(ls.len(), 2, "{z}");
        let hs = tree::halves(p); assert!(ls[0].starts_with(&tree::name(hs[0])) && ls[1].starts_with(&tree::name(hs[1])), "{z}");
        p = *hs.iter().find(|h| { let (a, b) = tree::span(**h); a <= target as u64 && target as u64 <= b }).unwrap();
    }
    let whole = r.rc.zoom(TH, target as u64, 1, 0).await;
    assert!(whole.starts_with("136+1|user (2023-11-1") && whole.contains(":36") && whole.contains("): long136 long136"), "with when, in the person's zone: {}", &whole[..80]);
    assert!(whole.ends_with(&text(136)), "the message whole");
    assert!(r.rc.zoom(TH, 3, 2, 0).await.starts_with("No line 3+2"), "id is a multiple of n");
    assert!(r.rc.zoom(TH, 0, 0, 0).await.contains("roots: 0+256, 256+32, 288+8, 296+4"));
}

#[tokio::test(flavor = "multi_thread")] async fn between_batches_each_view_starts_with_the_last_one_so_the_cache_holds() {
    let home = crate::plat::tmp::dir("recall-cache"); std::fs::write(home.join("events.jsonl"), base_wide(520)).unwrap();
    let r = rig_in(home, StandIn::default()).await; r.build().await;
    let (mut prev, mut broke, mut n) = (r.rc.view(TH).await, 0usize, 520usize);
    let views0 = r.log().iter().filter(|e| e["$"] == "RecallViewV2").count();
    for _ in 0..25 {
        let ev: Vec<Value> = (n..n + 12).map(|i| serde_json::from_str(&msg_wide(i)).unwrap()).collect();
        r.hub.commit_many(&ev).await.unwrap(); n += 12; r.build().await;
        let v = r.rc.view(TH).await;
        let head = prev.strip_suffix("</chat>").unwrap();
        if !v.starts_with(head) { broke += 1 }
        prev = v;
    }
    let views = r.log().iter().filter(|e| e["$"] == "RecallViewV2").count() - views0;
    assert!(views >= 1, "320 wide messages more pass 128 KB again");
    assert_eq!(broke, views, "the view changes before its end only when a batch merges it");
    assert!(views <= 3, "{views} batches");
}

#[tokio::test(flavor = "multi_thread")] async fn the_turns_own_messages_are_left_to_the_turn() {
    let r = rig("own", 5, StandIn::default()).await; // 0 user, 1 you, 2 user, 3 you (long), 4 user
    r.add(5, 7).await; // 5 you, 6 user: the turn's message
    let v = r.rc.view(TH).await;
    assert!(v.contains("5+1|you: message 5") && !v.contains("6+1|"), "{v}");
    assert!(v.contains("3+1|you: long3") && v.contains("(zoom it)"), "a long message not written yet shows cut");
    assert!(v.starts_with(tree::DOC) && v.ends_with("</chat>"));
    let r = rig("none", 0, StandIn::default()).await; assert_eq!(r.rc.view(TH).await, "");
}

#[tokio::test(flavor = "multi_thread")] async fn a_restart_finds_the_tree_and_goes_on_where_it_stopped() {
    let r = rig("restart", 500, StandIn::default()).await;
    // half a round: a few calls' lines, then the hub goes
    { let mut n = 0; while n < 80 { let b = r.rc.batch(TH).await.unwrap(); n += r.rc.write(TH, b).await } }
    let before = r.kept().await; assert!(before.written() >= 80);
    let v1 = r.rc.view(TH).await;
    let log = std::fs::read_to_string(r.home.join("events.jsonl")).unwrap();
    let home = crate::plat::tmp::dir("recall-restart-2"); std::fs::write(home.join("events.jsonl"), &log).unwrap();
    let r2 = rig_in(home, StandIn::default()).await;
    assert_eq!(r2.kept().await, before, "the tree and the kept view fold from the log");
    assert_eq!(r2.rc.view(TH).await, v1, "the same view, so the cache holds across the restart");
    r2.build().await;
    let noted: Vec<String> = r2.log().into_iter().filter(|e| e["$"] == "RecallNotedV2").flat_map(|e| e["nodes"].as_array().unwrap().iter().map(|n| format!("{}/{}", n[0], n[1])).collect::<Vec<_>>()).collect();
    let mut u = noted.clone(); u.sort(); u.dedup(); assert_eq!(u.len(), noted.len(), "nothing written before the restart is written again");
    let kept = r2.kept().await; for p in tree::roots(500) { assert!(kept.at(p).is_some()) }
}


#[tokio::test(flavor = "multi_thread")] async fn every_client_hears_how_far_the_memory_is_written_held_behind_and_caught_up() {
    let r = rig("progress", 40, StandIn { skip: AtomicUsize::new(1), ..Default::default() }).await;
    // one call at a time: with two at once (recall.jobs' default) the stand-in fails only one, and the other's answer clears the hold
    r.hub.commit_many(&[json!({"$":"SettingSet","key":"recall.jobs","value":"1","at":1700000000})]).await.unwrap();
    let _ = r.bots.world().await;
    // nothing written: the long messages are behind, the short ones are their own lines already
    let p = r.rc.measure(TH).await; let long = (0..40).filter(|i| i % 7 == 3).count() as u64;
    assert_eq!((p.messages, p.total, p.behind), (40, progress::lines(40), long)); assert_eq!(p.done, 40 - long); assert!(p.left > 0 && p.view > 0 && p.retry.is_none());
    let mut frames = r.hub.frames.subscribe();
    // the outage holds the thread: its words say so, with the time it is asked again, and the clients hear it
    assert_eq!(r.rc.round().await, 0);
    let v = progress::shown(&r.hub.cfg.home, TH).expect("published");
    assert_eq!(v["state"], "held", "{v}"); assert!(v["status"].as_str().unwrap().starts_with("held: retry at "), "{v}"); assert!(v["retryAt"].as_u64().unwrap() > 0);
    let mut heard = false; while let Ok(f) = frames.try_recv() { if f["t"] == "memory" && f["thread"] == TH { heard = true } } assert!(heard, "a memory frame");
    // the hold passed: the compactor writes everything and the words say caught up, every line there
    r.rc.hold.lock().unwrap().clear(); r.build().await; r.rc.round().await;
    let v = progress::shown(&r.hub.cfg.home, TH).unwrap();
    assert_eq!((v["state"].as_str(), v["pct"].as_u64(), v["status"].as_str()), (Some("caught"), Some(100), Some("caught up")), "{v}");
    assert_eq!(v["done"], v["total"]); assert!(v["line"].as_str().unwrap().starts_with("memory: 100% written · view "), "{v}");
    // the phones' and the web's thread row carries it; a thread without infinite context has none
    { let g = r.hub.model().await; assert_eq!(crate::data::thread_row_memory(&r.hub, &g, TH), v); }
    // the bot's Settings show it too
    let pg = crate::bots::bot_page_from(&r.hub, BOT, "settings", 1000, 0).await.unwrap(); assert_eq!(pg["recall"]["progress"], v);
    // turned off: the words go, and the clients hear it
    r.hub.commit_many(&[json!({"$":"SettingSet","key":"recall.bots","value":"off","at":1700000001})]).await.unwrap();
    r.rc.round().await; assert!(progress::shown(&r.hub.cfg.home, TH).is_none());
    { let g = r.hub.model().await; assert!(crate::data::thread_row_memory(&r.hub, &g, TH).is_null()); }
}

#[tokio::test(flavor = "multi_thread")]
async fn measure_and_view_avoid_per_leaf_store_get_and_match_exact_sizes() {
    let n = 5000usize;
    let r = rig("scale-measure", n, StandIn::default()).await;
    // Write a few batches so the tree has both written RecallNoted nodes and thousands of unwritten leaves.
    while r.kept().await.written() < 32 {
        let b = r.rc.batch(TH).await.unwrap();
        assert!(r.rc.write(TH, b).await > 0);
    }
    let leaves = r.rc.leaves(TH).await;
    let kept = r.kept().await;
    assert_eq!(leaves.len(), n);
    assert!(kept.written() >= 32);

    // Exactness check: Reader::size(p) must match `tree::line(p, &r.shown(p)).len() + 1` bit-for-bit
    // across short leaves, long clipped leaves, and written RecallNoted nodes.
    let rd = Reader::with_lens(&r.hub.store, &kept, &leaves, &r.rc.noted_lens);
    rd.preload_noted_lens(&kept.all_lines());
    for i in 0..200u64 {
        let p = (0, i);
        assert_eq!(rd.size(p), tree::line(p, &rd.shown(p)).len() + 1, "leaf {i} size mismatch");
    }
    for l in 1..=4u32 {
        for i in 0..8u64 {
            let p = (l, i);
            assert_eq!(rd.size(p), tree::line(p, &rd.shown(p)).len() + 1, "node {p:?} size mismatch");
        }
    }

    // Simulate old O(N) per-leaf `store.get` scan (as Reader::size previously did on every measure_of).
    let t_old = std::time::Instant::now();
    let mut old_bytes = 0usize;
    for (i, l) in leaves.iter().enumerate() {
        let raw = r.hub.store.get(l.seq as usize - 1).unwrap();
        let (w, t, _) = message_of(&raw).unwrap();
        let s = tree::said(WHO[w as usize], &t);
        let shown = if s.len() <= tree::NODE { s } else { tree::clip(&s) };
        old_bytes += tree::line((0, i as u64), &shown).len() + 1;
    }
    let old_dur = t_old.elapsed();

    // Warm noted_lens once, then benchmark steady-state measure() and view().
    let p1 = r.rc.measure(TH).await;
    let t_measure = std::time::Instant::now();
    let p2 = r.rc.measure(TH).await;
    let measure_dur = t_measure.elapsed();

    let t_view = std::time::Instant::now();
    let v = r.rc.view(TH).await;
    let view_dur = t_view.elapsed();

    assert_eq!(p1, p2);
    assert_eq!(p2.messages, n as u64);
    assert!(old_bytes > tree::HIGH && p2.view > tree::HIGH as u64);
    assert!(v.starts_with(tree::DOC) && v.ends_with("</chat>"));
    assert!(v.contains("older lines are left out for size"), "unmerged backlog drops oldest lines cleanly");
    eprintln!(
        "bench bots::recall ({n} leaves): old_per_leaf_store_get={:?}, new_measure={:?}, new_view={:?}",
        old_dur, measure_dur, view_dur
    );
}

#[test]
fn strict_answers_need_both_halves_and_the_real_dates() {
    let task=((3,7),"[2026-11-30 23:59] user: router revision\n[2026-12-01 00:01] you: shipped dock".to_string());
    for bad in ["router dock", "router revision is ready", "flying pink elephants",
        "shipped dock with no left half", "1/123|router revision shipped dock", "router 2+4|shipped dock",
        "router is not a summary of shipped dock","router MALFORMED shipped dock","router cannot emit shipped dock",
        "router not provided shipped dock","Reply format only. router shipped dock",
        "[10/01–12/01] router and shipped dock"] {
        assert!(compact::answers(&format!("3/7|{bad}"),std::slice::from_ref(&task)).is_empty(),"{bad}");
    }
    let good=format!("router revision {} shipped dock","x".repeat(550));
    let answers=compact::answers(&format!("3/7|{good}\n1/0|unrequested"),&[task]);
    assert_eq!(answers.len(),1);
    assert_eq!(answers[&(3,7)],format!("[11/30–12/01] {good}"));
}

#[tokio::test]
async fn pending_checks_cross_reads_but_never_hide_a_person_or_an_alert(){
    let r=rig("pending",0,StandIn::default()).await;
    let post=|msg:&str,role:&str,text:&str|json!({"$":"MessagePosted","thread":TH,"msg":msg,"role":role,"text":text,"at":1700000000});
    let wake=|id:&str|post(id,"system",&crate::bots::uber::restarted_text("upgrade"));
    let tool=|s:&str|json!({"$":"ActivityLogged","thread":TH,"tone":"tool","act":"a","kind":"tool","summary":s,"at":1700000000});
    r.hub.commit_many(&[wake("r1"),tool("Bash: echo notify_person")]).await.unwrap();
    assert!(r.rc.leaves(TH).await.is_empty());
    r.hub.commit_many(&[post("a1","assistant","Restart check complete."),wake("r2"),tool("mcp__backplane__notify_person"),
        post("a2","assistant","Restart check complete, notified."),wake("r3"),post("tell:1","assistant","Need a decision"),
        post("a3","assistant","Done."),wake("r4"),post("u","user","You were restarted"),post("a4","assistant","Real answer")]).await.unwrap();
    let leaves=r.rc.leaves(TH).await;
    assert_eq!(leaves.iter().map(|l|l.who).collect::<Vec<_>>(),vec![3,1,3,1,1,0,1]);
    assert!(r.rc.zoom(TH,3,1,0).await.contains("Need a decision"));
    r.hub.commit_many(&[wake("r5"),post("t:worker:1","user","[Backplane] worker update"),post("a5","assistant","Restart check complete.")]).await.unwrap();
    assert_eq!(r.rc.leaves(TH).await.len(),8);
    assert!(r.rc.zoom(TH,7,1,0).await.contains("worker update"));
    assert_eq!(r.log().iter().filter(|e| e["$"]=="ActivityLogged" && e["tone"]=="tool").count(),2);
}

#[tokio::test]
async fn legacy_and_archived_rows_replay_in_separate_trees_and_search_opens_the_original(){
    let r=rig("archive",320,StandIn::default()).await;
    let old=r.hub.store.len();
    r.hub.commit_many(&[json!({"$":"RecallNoted","thread":TH,"nodes":[[1,0,"legacy summary"]],"at":1}),
        json!({"$":"RecallView","thread":TH,"parts":[[1,0]],"at":2})]).await.unwrap();
    let report=r.hub.store.compact(&crate::store::CompactConfig{trigger_bytes:8192,hot_target_bytes:4096,segment_bytes:16384,frame_bytes:4096,min_archive_bytes:2048}).unwrap();
    assert!(report.lines_archived>10);
    let w=r.bots.world().await;
    assert_eq!(w.recall[TH].at((1,0)),Some((old+1,0)));
    assert_eq!(w.recall[TH].parts,vec![(1,0)]);
    assert!(!w.recall_v2.contains_key(TH));
    let mut checkpoint=serde_json::to_value(&*w).unwrap();
    checkpoint.as_object_mut().unwrap().remove("recall_v2");
    let legacy:World=serde_json::from_value(checkpoint).unwrap();
    assert_eq!(legacy.recall[TH].parts,vec![(1,0)]);
    assert!(legacy.recall_v2.is_empty());
    drop(w);
    r.rc.migrate(TH).await;
    let kept=r.kept().await;
    assert!(kept.indexed && kept.at((1,0)).unwrap().0>old+2);
    assert_eq!(r.rc.stats(TH).await.2,0);
    let n=r.hub.store.len();
    r.rc.migrate(TH).await;
    assert_eq!(r.hub.store.len(),n);
    let tools=Tools(r.rc.clone());
    assert_eq!(tools.list(TH)[1]["name"],"memory_search");
    assert!(!tools.call("unrelated","memory_search",&json!({})).await.0);
    let (ok,hits)=tools.call(TH,"memory_search",&json!({"query":"message 2 about","role":"user","from_date":"2023-11-14","to_date":"2023-11-14","limit":1})).await;
    assert!(ok);
    assert_eq!(hits[0]["id"],2);
    assert!(hits[0]["date_iso"].as_str().unwrap().starts_with("2023-11-14T"));
    let (ok,whole)=tools.call(TH,"memory_zoom",&json!({"id":hits[0]["id"],"n":1})).await;
    assert!(ok && whole.as_str().unwrap().ends_with(&text(2)));
    let last=r.rc.search(TH,&json!({"last_hours":1,"role":"assistant","query":""}),1700003917).await.unwrap();
    assert_eq!(last.as_array().unwrap().len(),2);
    assert_eq!((last[0]["id"].as_u64(),last[1]["id"].as_u64()),(Some(319),Some(317)));
    assert!(r.rc.search(TH,&json!({"from_date":"2023-02-29"}),0).await.is_err());
    assert_eq!(r.rc.search(TH,&json!({"to_date":"2023-11-13"}),0).await.unwrap(),json!([]));
    assert!(r.rc.zoom(TH,0,2,0).await.contains("message 0"));
    assert!(!r.rc.view(TH).await.contains("legacy summary"));
}

#[tokio::test]
async fn poisoned_nodes_and_their_parents_can_be_replaced(){
    let r=rig("repair",8,StandIn::default()).await;
    r.build().await;
    let prior=r.kept().await;
    r.hub.commit_many(&[json!({"$":"RecallNotedV2","thread":TH,"nodes":[[1,0,"[11/14–11/14] summary of unrelated elephants"]],"at":1}),
        json!({"$":"RecallViewV2","thread":TH,"parts":[[1,0]],"at":2})]).await.unwrap();
    assert!(!r.rc.view(TH).await.contains("elephants"));
    assert!(r.rc.stats(TH).await.2>0);
    r.build().await;
    let after=r.kept().await;
    for p in [(1,0),(2,0),(3,0)] {assert!(after.at(p).unwrap().0>prior.at(p).unwrap().0);}
    assert_eq!(after.at((1,1)),prior.at((1,1)));
    assert_eq!(r.rc.stats(TH).await.2,0);
}

/// Optional local replay. Supply a per-thread event export, never a live hub
/// home. All writes go to a temporary store and only aggregate metrics are printed.
#[tokio::test]
#[ignore = "requires an offline thread export and BACKPLANE_COPY=1"]
async fn audit_export(){
    assert_eq!(std::env::var("BACKPLANE_COPY").as_deref(),Ok("1"));
    let file=std::env::var("RECALL_EXPORT").unwrap();
    let th=std::env::var("RECALL_THREAD").unwrap();
    let bot=std::env::var("RECALL_BOT").unwrap();
    let home=crate::plat::tmp::dir("recall-audit");
    let mut bytes=std::fs::read(file).unwrap();
    bytes.extend_from_slice(b"\n{\"$\":\"SettingSet\",\"key\":\"recall.bots\",\"value\":\"on\",\"at\":1}\n");
    std::fs::write(home.join("events.jsonl"),bytes).unwrap();
    let r=rig_in(home,StandIn::default()).await;
    assert!(r.rc.on(&th));
    let before=r.hub.store.len();
    if std::env::var_os("RECALL_OBSERVE").is_none(){r.rc.migrate(&th).await;}
    let leaves=r.rc.leaves(&th).await;
    let kept=r.rc.kept(&th,&leaves).await;
    let stats=r.rc.stats(&th).await;
    let view=r.rc.view(&th).await;
    let mut first=None;
    let mut whole=None;
    let mut l0=0;
    let mut verbatim=0;
    let mut merges=0;
    let mut dates=0;
    for line in view.split_once("\n<chat>\n").unwrap().1.lines(){
        let Some((name,text))=line.split_once('|') else {continue};
        let Some((id,size))=name.split_once('+') else {continue};
        let id=id.parse::<usize>().unwrap();
        if size=="1"{
            l0+=1;
            first.get_or_insert(leaves[id].at);
            if kept.at((0,id as u64)).is_none() && leaves[id].bytes<=tree::NODE as u32 {
                whole.get_or_insert(leaves[id].at);
                verbatim+=1;
            }
        } else {
            merges+=1;
            if text.starts_with('[') && text.get(6..).is_some_and(|t|t.starts_with('–')) {dates+=1}
        }
    }
    let now=leaves.last().unwrap().at;
    let hours=|t:Option<u64>| now.saturating_sub(t.unwrap_or(now)) as f64/3600.0;
    let invalid=r.rc.audit.lock().await[&th].bad.len();
    eprintln!("AUDIT appended={} leaves={} written={} ready={} invalid={invalid} view={} l0={l0} verbatim={verbatim} horizon={:.2} verbatim_horizon={:.2} merged={merges} dated={dates} omitted={}",r.hub.store.len()-before,stats.0,stats.1,stats.2,view.len(),hours(first),hours(whole),view.contains("older lines are left out"));
    let mut levels=vec![];
    for level in 0..=20 {
        let reader=Reader::new(&r.hub.store,&kept,&leaves);
        let missing:Vec<_>=(0..(leaves.len() as u64>>level)).filter(|i|!reader.built((level,*i))).collect();
        if !missing.is_empty(){levels.push((level,missing.len(),missing[0]));}
    }
    eprintln!("AUDIT missing={levels:?}");
    let qs:Vec<Value>=serde_json::from_str(&std::env::var("RECALL_QUERIES").unwrap_or("[]".into())).unwrap();
    for (i,args) in qs.iter().enumerate(){
        let hits=r.rc.search(&th,args,now).await.unwrap();
        let id=hits[0]["id"].as_u64().unwrap();
        let full=r.rc.zoom(&th,id,1,0).await;
        let query=args["query"].as_str().unwrap_or("");
        let exact=query.split_whitespace().all(|term|full.to_lowercase().contains(&term.to_lowercase()));
        eprintln!("AUDIT query={i} id={id} date={} one_hop={exact}",hits[0]["date_iso"]);
        assert!(exact);
    }
    let w=r.bots.world_read().await;
    let ms:Vec<_>=w.mems.values().filter(|m|m.bot==bot).collect();
    let archived=ms.iter().filter(|m|crate::bots::memory::archived(m,now)).count();
    let query=std::env::var("RECALL_MEMORY_QUERY").unwrap_or_default();
    let block=crate::bots::mail::route::mem_block(&ms,&query,now);
    let kinds=["pref","fact","howto","note"].map(|k|block.matches(&format!("- [{k}] ")).count());
    let stale=ms.iter().filter(|m|crate::bots::memory::archived(m,now) && block.contains(&crate::bots::mail::route::mem_line(m))).count();
    eprintln!("AUDIT memories={} archived={archived} stale_shown={stale} kinds={kinds:?}",ms.len());
    assert!(levels.is_empty());
    assert!(!view.contains("older lines are left out"));
    assert_eq!(invalid+stale,0);
    assert_eq!(merges,dates);
}

#[tokio::test(flavor = "multi_thread")]
async fn warm_restart_loads_recall_ckpt_with_zero_get_many_calls() {
    let r = rig("ckpt-warm", 64, StandIn::default()).await;
    assert!(r.build().await > 0, "compactor writes recall nodes");
    let expected = r.rc.publish(TH, true).await;
    r.rc.save_ckpt_if_dirty().await;

    // Compact the log into zstd archive segments so cold reads hit real archive frames.
    let rep = r.hub.store.compact(&crate::store::CompactConfig {
        trigger_bytes: 1024,
        hot_target_bytes: 2048,
        segment_bytes: 8 * 1024,
        frame_bytes: 2048,
        min_archive_bytes: 512,
    }).expect("compact succeeds");
    assert!(rep.lines_archived > 0, "messages and RecallNoted lines are archived");

    // 1. Cold restart (no recall.json): measure how many store.get_many calls publish() makes.
    let ckpt_path = recall_ckpt_path(&r.hub.store);
    let saved_ckpt = std::fs::read(&ckpt_path).expect("recall.json persisted");
    std::fs::remove_file(&ckpt_path).unwrap();

    r.hub.store.reset_get_many_calls();
    let t_cold = std::time::Instant::now();
    let cold_rc = Recall::new(&r.bots, r.w.clone());
    let cold_pub = cold_rc.publish(TH, true).await;
    let cold_ms = t_cold.elapsed().as_secs_f64() * 1e3;
    let cold_calls = r.hub.store.get_many_calls();
    let cold_items = r.hub.store.get_many_items();
    assert_eq!(cold_pub, expected);
    assert!(cold_calls > 0, "cold restart without recall.json must read archived lines via get_many");

    // 2. Warm restart (with recall.json restored): zero store.get_many calls on boot publish().
    std::fs::write(&ckpt_path, &saved_ckpt).unwrap();
    r.hub.store.reset_get_many_calls();
    let t_warm = std::time::Instant::now();
    let warm_rc = Recall::new(&r.bots, r.w.clone());
    let warm_pub = warm_rc.publish(TH, true).await;
    let warm_ms = t_warm.elapsed().as_secs_f64() * 1e3;
    let warm_calls = r.hub.store.get_many_calls();
    let warm_items = r.hub.store.get_many_items();
    assert_eq!(warm_pub, expected, "warm restart must match cold progress identically");
    assert_eq!(warm_calls, 0, "warm restart with recall.json must do 0 store.get_many calls (got {warm_calls})");
    assert_eq!(warm_items, 0);

    // 3. Appending new messages after a warm restart only reads the new lines incrementally.
    r.add(64, 68).await;
    let _ = r.bots.world().await;
    r.hub.store.reset_get_many_calls();
    let _ = warm_rc.publish(TH, true).await;
    let inc_items = r.hub.store.get_many_items();
    assert!(inc_items <= 4, "incremental update after warm restart should only read the 4 new messages (read {inc_items})");

    // 4. Corrupt checkpoint falls back safely without panicking.
    std::fs::write(&ckpt_path, b"{not json").unwrap();
    let fallback_rc = Recall::new(&r.bots, r.w.clone());
    let fallback_pub = fallback_rc.publish(TH, true).await;
    assert_eq!(fallback_pub["messages"], json!(68));

    eprintln!(
        "BENCH recall.warm_restart: cold={cold_ms:.2}ms ({cold_calls} get_many calls, {cold_items} items) vs warm={warm_ms:.2}ms ({warm_calls} get_many calls, {warm_items} items)"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn leaf_texts_cache_zero_get_many_on_warm_view_batch_zoom_and_quarantine_bench() {
    // 1. Build a conversation with 96 short + long messages and partial summaries, then compact into zstd archive segments.
    let r = rig("leaf-cache-bench", 96, StandIn::default()).await;
    assert!(r.build().await > 0, "initial compactor pass writes nodes");
    // Append 32 more un-summarized short & long leaves so view() has both RecallNoted and raw leaf reads.
    r.add(96, 128).await;
    let _ = r.bots.world().await;

    let rep = r.hub.store.compact(&crate::store::CompactConfig {
        trigger_bytes: 1024,
        hot_target_bytes: 2048,
        segment_bytes: 8 * 1024,
        frame_bytes: 2048,
        min_archive_bytes: 512,
    }).expect("compact succeeds");
    assert!(rep.lines_archived > 0, "expected archived lines");

    // 2. First view() populates noted_texts and leaf_texts.
    let expected_view = r.rc.view(TH).await;
    assert!(!expected_view.is_empty());

    // Parity against uncached Reader::new
    let leaves = r.rc.leaves(TH).await;
    let kept = r.rc.kept(TH, &leaves).await;
    let mut to = leaves.len();
    while to > 0 && matches!(leaves[to - 1].who, 0 | 3) { to -= 1; }
    let uncached_view = {
        let rd = Reader::new(&r.hub.store, &kept, &leaves);
        let (parts, _) = tree::fit(&kept.parts, to as u64, &|p| rd.size(p), &|p| rd.built(p), HIGH);
        let mut from = 0usize;
        let mut total: usize = parts.iter().map(|p| rd.size(*p)).sum();
        while total > HIGH && from < parts.len() { total -= rd.size(parts[from]); from += 1; }
        let lines: Vec<String> = parts[from..].iter().map(|p| tree::line(*p, &rd.shown(*p))).collect();
        tree::block_with_left(&lines, HIGH, from > 0)
    };
    assert_eq!(expected_view, uncached_view, "cached Recall::view must match uncached Reader::new bit-for-bit");

    // 3. Warm Recall::view() must do 0 store.get_many calls!
    r.hub.store.reset_get_many_calls();
    let warm_view = r.rc.view(TH).await;
    assert_eq!(warm_view, expected_view);
    assert_eq!(r.hub.store.get_many_calls(), 0, "warm Recall::view must do 0 store.get_many calls");

    // 4. Warm Recall::zoom() on a cached leaf and on a non-leaf node must match uncached Reader::new and do 0 get_many calls.
    let zoom_leaf_id = (to - 1) as u64;
    let zone = {
        let w = r.bots.world_read().await;
        let z = super::super::clock::Zones { settings: &w.settings };
        z.rule(&z.person()).unwrap_or_else(super::super::clock::TzRule::utc0)
    };
    let expected_zoom_leaf = {
        let rd = Reader::new(&r.hub.store, &kept, &leaves);
        let (w, text, t) = rd.message(zoom_leaf_id).unwrap();
        format!("{zoom_leaf_id}+1|{} ({}): {}", WHO[w as usize], zone.iso(t), text)
    };
    r.hub.store.reset_get_many_calls();
    let warm_zoom_leaf = r.rc.zoom(TH, zoom_leaf_id, 1, 0).await;
    assert_eq!(warm_zoom_leaf, expected_zoom_leaf);
    assert_eq!(r.hub.store.get_many_calls(), 0, "warm Recall::zoom(leaf) must do 0 store.get_many calls");

    let warm_zoom_root = r.rc.zoom(TH, 0, 2, 0).await;
    assert!(!warm_zoom_root.is_empty());

    // 5. Recall::batch() with caches must match uncached Reader::new exact batch output.
    let batch_cached = r.rc.batch(TH).await;
    let batch_uncached = {
        let rd = Reader::new(&r.hub.store, &kept, &leaves);
        let todo = tree::todo(leaves.len() as u64, &|p| rd.built(p));
        let recent = |p: &Part| p.0 == 0 && p.1 as usize + RECENT >= leaves.len();
        let (mut out, mut bytes) = (Vec::new(), 0usize);
        for p in todo.iter().filter(|p| recent(p)).chain(todo.iter().filter(|p| !recent(p))) {
            if out.first().is_some_and(|(first, _): &(Part, String)| first.0 != p.0) { continue }
            let Some(src) = rd.source(*p) else { continue };
            if !out.is_empty() && (out.len() >= BATCH || bytes + src.len() > BATCH_BYTES) { break }
            bytes += src.len(); out.push((*p, src));
        }
        if out.is_empty() { None } else { Some(out) }
    };
    assert_eq!(batch_cached, batch_uncached, "spawn_blocking cached Recall::batch must match uncached Reader::new");

    // 6. Quarantine count change must immediately invalidate LeafTextsCache & NotedTextsCache.
    {
        let mut lt = r.rc.leaf_texts.lock().unwrap();
        assert!(!lt.new.is_empty(), "leaf_texts must be populated after warm view");
        let q = lt.quarantine;
        assert!(lt.get(q + 1, leaves[0].seq as usize).is_none());
        assert!(lt.new.is_empty() && lt.old.is_empty() && lt.bytes == 0, "quarantine bump must clear LeafTextsCache");
    }

    // 7. Microbenchmark: before (no leaf_texts cache, re-reading archived leaves every turn) vs after (warm leaf_texts cache).
    let iters = 20usize;
    let t_before = std::time::Instant::now();
    for _ in 0..iters {
        let rd = Reader::with_caches(&r.hub.store, &kept, &leaves, &r.rc.noted_lens, Some(&r.rc.noted_texts), None);
        let (parts, _) = tree::fit(&kept.parts, to as u64, &|p| rd.size(p), &|p| rd.built(p), HIGH);
        let mut from = 0usize;
        let mut total: usize = parts.iter().map(|p| rd.size(*p)).sum();
        while total > HIGH && from < parts.len() { total -= rd.size(parts[from]); from += 1; }
        rd.preload_parts(&parts[from..]);
        let lines: Vec<String> = parts[from..].iter().map(|p| tree::line(*p, &rd.shown(*p))).collect();
        std::hint::black_box(tree::block_with_left(&lines, HIGH, from > 0));
    }
    let before_ms = t_before.elapsed().as_secs_f64() * 1e3 / iters as f64;

    // Re-warm leaf_texts after the quarantine test above
    let _ = r.rc.view(TH).await;
    r.hub.store.reset_get_many_calls();
    let t_after = std::time::Instant::now();
    for _ in 0..iters {
        let rd = Reader::with_caches(&r.hub.store, &kept, &leaves, &r.rc.noted_lens, Some(&r.rc.noted_texts), Some(&r.rc.leaf_texts));
        let (parts, _) = tree::fit(&kept.parts, to as u64, &|p| rd.size(p), &|p| rd.built(p), HIGH);
        let mut from = 0usize;
        let mut total: usize = parts.iter().map(|p| rd.size(*p)).sum();
        while total > HIGH && from < parts.len() { total -= rd.size(parts[from]); from += 1; }
        rd.preload_parts(&parts[from..]);
        let lines: Vec<String> = parts[from..].iter().map(|p| tree::line(*p, &rd.shown(*p))).collect();
        std::hint::black_box(tree::block_with_left(&lines, HIGH, from > 0));
    }
    let after_ms = t_after.elapsed().as_secs_f64() * 1e3 / iters as f64;
    let after_calls = r.hub.store.get_many_calls();
    assert_eq!(after_calls, 0);
    eprintln!(
        "BENCH_RECALL_LEAF_CACHE (128 archived msgs): before_no_leaf_cache={before_ms:.3}ms -> after_leaf_cache={after_ms:.3}ms ({:.1}x, get_many={after_calls})",
        before_ms / after_ms.max(0.0001)
    );
}
