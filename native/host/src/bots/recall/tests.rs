//! The memory tree against a real Hub on a temp home, with a stand-in compactor (no model, no network): building and merging, the
//! view's bound, zoom down to a message, the view's prefix between turns (the provider's cache), and a restart.
use super::*;
use crate::{api::Fut, hub::{Cfg, Hub}, presenter::Canned};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

const BOT: &str = "b1"; const TH: &str = "tb1";

/// The stand-in compactor: one dated extract per task.
/// `skip`: the calls it answers with nothing (an outage); `drop_first`: it leaves out the first task of each answer.
#[derive(Default)] struct StandIn { calls: AtomicUsize, skip: AtomicUsize, drop_first: bool }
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

            if self.drop_first && !out.is_empty() { out.remove(0); }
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
    async fn kept(&self) -> Kept { self.bots.world().await.recall_v2.get(TH).cloned().unwrap_or_default() }
    fn log(&self) -> Vec<Value> { self.hub.store.range(0, usize::MAX).unwrap().iter().filter_map(|l| serde_json::from_str(l).ok()).collect() }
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
    let r = rig("drop", 4, StandIn { drop_first: true, ..Default::default() }).await;
    r.build().await;
    assert!(r.rc.deferred.lock().unwrap().contains_key(&(TH.to_owned(),(0,3))));
    let kept = r.kept().await;
    assert!(kept.at((0,3)).is_none() && kept.at((2,0)).is_none());
    assert!(r.rc.stats(TH).await.2 > 0);
    assert!(!r.rc.view(TH).await.contains("0+2|0+1|"));
}

/// Wider short message (~280 B, still < NODE=512) for 48 KB view-bound tests so crossing HIGH takes ~1000 messages instead of 5000.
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

#[tokio::test(flavor = "multi_thread")] async fn the_view_stays_under_48_kb_and_keeps_the_newest_messages_whole() {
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
    // a batch merged it to about two thirds and kept that
    assert!(r.log().iter().any(|e| e["$"] == "RecallViewV2" && e["thread"] == TH));
    assert!(v.len() <= tree::DOC.len() + HIGH * 2 / 3 + 64, "merged to two thirds: {}", v.len());
    // the oldest lines cover the most
    let first: u64 = v.split("<chat>\n").nth(1).unwrap().split('|').next().unwrap().split('+').nth(1).unwrap().parse().unwrap();
    assert!(first >= 16, "{first}");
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
    assert_eq!(leaves.iter().map(|l|l.who).collect::<Vec<_>>(),vec![3,1,1,3,0,1]);
    assert!(r.rc.zoom(TH,2,1,0).await.contains("Need a decision"));
    r.hub.commit_many(&[wake("r5"),post("t:worker:1","user","[Backplane] worker update"),post("a5","assistant","Restart check complete.")]).await.unwrap();
    assert_eq!(r.rc.leaves(TH).await.len(),7);
    assert!(r.rc.zoom(TH,6,1,0).await.contains("worker update"));
    assert_eq!(r.log().iter().filter(|e| e["$"]=="ActivityLogged" && e["tone"]=="tool").count(),2);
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


/// recall.json has no stamp of its code, only `RECALL_CKPT_TAG`: what it holds after a fixed history is written down (fold_golden.rs).
#[tokio::test(flavor = "multi_thread")] async fn fold_golden_recall() {
    let r = rig("golden", 60, StandIn::default()).await;
    r.hub.commit_many(&[json!({"$":"SettingSet","key":"recall.jobs","value":"1","at":1700000000})]).await.unwrap(); r.build().await; let _ = r.rc.view(TH).await; r.rc.mark_ckpt_dirty(); r.rc.save_ckpt_if_dirty().await;
    let mut v: Value = serde_json::from_slice(&crate::ckpt::read_summed(&recall_ckpt_path(&r.hub.store)).unwrap()).unwrap();
    for k in ["sum", "stamp", "fp", "lines"] { v[k] = Value::Null } // (the hub's own lines may be among the log's)
    assert!(!v["msgs"][TH]["leaves"].as_array().unwrap().is_empty() && v["audit"][TH].is_object() && !v["noted_lens"].as_array().unwrap().is_empty(), "{v}");
    // which lines the compactor wrote its nodes on is the log's, not the fold's
    v["audit"][TH]["through"] = Value::Null; let lens: Vec<Value> = v["noted_lens"].as_array().unwrap().iter().flat_map(|x| x[1].as_array().unwrap().clone()).collect(); v["noted_lens"] = lens.into();
    crate::fold_golden::check("RECALL", crate::ckpt::fnv(RECALL_CKPT_TAG), v);
}

#[tokio::test(flavor = "multi_thread")]
async fn stats_uses_caches_and_matches_uncached_reader() {
    let r = rig("stats-cache", 64, StandIn::default()).await;
    // Partial compaction so `left > 0`
    { let b = r.rc.batch(TH).await.unwrap(); r.rc.write(TH, b).await; }

    let leaves = r.rc.leaves(TH).await;
    let kept = r.rc.kept(TH, &leaves).await;
    let uncached = Reader::new(&r.hub.store, &kept, &leaves);
    let expected = (leaves.len(), kept.written(), tree::todo(leaves.len() as u64, &|p| uncached.built(p)).len());

    // First call populates stats_cache + noted_lens
    let got1 = r.rc.stats(TH).await;
    assert_eq!(got1, expected, "cold Recall::stats must match uncached Reader::new");

    // Repeated warm calls must hit stats_cache with 0 store.get_many calls
    r.hub.store.reset_get_many_calls();
    for _ in 0..5 {
        let got = r.rc.stats(TH).await;
        assert_eq!(got, expected);
    }
    assert_eq!(r.hub.store.get_many_calls(), 0, "warm Recall::stats must make 0 store.get_many calls");

    // Advancing the tree invalidates stats_cache and returns the updated counts
    r.build().await;
    let got_done = r.rc.stats(TH).await;
    assert_eq!(got_done.0, 64);
    assert_eq!(got_done.2, 0);
}

#[test]
fn audit_private_check_survives_tells_and_backend_steers() {
    for answer in [
        "Restart check clean.",
        "Post-restart check clean.",
        "12/25 restart check clean.",
    ] {
        let mut check = Check::default();
        let mut leaves = vec![];
        for (seq, (msg, role, text)) in [
            ("r", "system", crate::bots::uber::restarted_text("upgrade")),
            ("tell:1", "assistant", "Important report".into()),
            ("t:worker:1", "user", "[Backplane] worker update".into()),
            ("a", "assistant", answer.into()),
        ]
        .into_iter()
        .enumerate()
        {
            leaf_of(
                seq as u32 + 1,
                &json!({"$":"MessagePosted","msg":msg,"role":role,"text":text}).to_string(),
                &mut check,
                &mut leaves,
                false,
            );
        }
        assert_eq!(leaves.iter().map(|l| l.seq).collect::<Vec<_>>(), [2, 3]);
    }
}

#[test]
fn audit_idle_delivery_only_filters_internal_routine_pauses() {
    let mut out = vec![];
    for (i, (msg, why)) in [
        ("t:room:r:pause:1", "every member has been idle for 5 minutes."),
        ("t:room:r:pause:2", "budget spent."),
        ("human", "every member has been idle for 5 minutes."),
        ("t:room:r:pause:idle:3", "idle."),
        (
            "t:room:r:pause:4",
            "every member has been idle for 5 minutes. Out of reach: peer.",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let text = format!("[Backplane] Swarm \"test\" (room r) paused itself: Paused: {why} swarm_control resumes it, raises its budget or stops it.");
        leaf_of(
            i as u32 + 1,
            &json!({"$":"MessagePosted","role":"user","msg":msg,"text":text}).to_string(),
            &mut Check::default(),
            &mut out,
            false,
        );
    }
    assert_eq!(out.iter().map(|l| l.seq).collect::<Vec<_>>(), [2, 3, 5]);
}

#[test]
fn audit_long_history_keeps_zoomable_bands_and_a_bounded_tail() {
    assert_eq!(HIGH, 48_000);
    let (parts, changed) = tree::fit(&[], 16900, &|_| 180, &|_| true, HIGH);
    assert!(changed && (31_800..=32_000).contains(&(parts.len() * 180)));
    assert!((110..=155).contains(&parts.iter().filter(|p| p.0 == 0).count()));
    let mut next = 0;
    for p in parts {
        assert_eq!(tree::span(p).0, next);
        next = tree::span(p).1 + 1;
    }
    assert_eq!(next, 16900);
}

#[tokio::test]
async fn audit_search_ranks_tight_phrases_and_reuses_raw_messages() {
    let r = rig("search-span", 0, StandIn::default()).await;
    for (i, text) in [
        format!("Spotify {} Spotify wrapped.", "é ".repeat(500)),
        "Spotify was wrapped".into(),
        format!("Spotify {} wrapped", "a ".repeat(7500)),
        "spotify_scratchpad.sh wrapped".into(),
    ]
    .into_iter()
    .enumerate()
    {
        r.hub.commit_many(&[json!({"$":"MessagePosted","thread":TH,"msg":format!("m{i}"),"role":"user","text":text,"at":1700000000})]).await.unwrap();
    }
    let hits = r.rc.search(TH, &json!({"query":"Spotify, wrapped?"}), 0).await.unwrap();
    assert_eq!(
        hits.as_array()
            .unwrap()
            .iter()
            .map(|h| h["id"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert!(hits[0]["snippet"].as_str().unwrap().contains("Spotify wrapped"));
    r.hub.store.reset_get_many_calls();
    let phrase =
        r.rc.search(TH, &json!({"query":"\"Spotify wrapped\""}), 0)
            .await
            .unwrap();
    assert_eq!(phrase.as_array().unwrap().len(), 1);
    assert_eq!(r.hub.store.get_many_calls(), 0);
    assert_eq!(
        r.rc.search(TH, &json!({"query":"Spotify wrapped","limit":1}), 0)
            .await
            .unwrap()[0]["id"],
        0
    );
}

#[tokio::test]
async fn audit_batch_waits_for_fresh_work_and_combines_independent_levels() {
    let r = rig("batch-fresh", 0, StandIn::default()).await;
    for i in 0..8 {
        r.hub.commit_many(&[json!({"$":"MessagePosted","thread":TH,"msg":format!("m{i}"),"role":"assistant","text":text(i),"at":now_s()})]).await.unwrap();
        if i == 1 {
            assert!(r.rc.batch(TH).await.is_none());
        }
    }
    let b = r.rc.batch(TH).await.unwrap();
    assert!(b.iter().any(|p| p.0 .0 == 0) && b.iter().any(|p| p.0 .0 == 1));
    let old = rig("batch-old", 2, StandIn::default()).await;
    assert_eq!(old.rc.batch(TH).await.unwrap().len(), 1);
}

#[tokio::test]
async fn audit_kept_reuses_nodes_and_line_index_until_revision_changes() {
    let r = rig("kept-index", 16, StandIn::default()).await;
    r.build().await;
    let leaves = r.rc.leaves(TH).await;
    let a = r.rc.kept(TH, &leaves).await;
    let b = r.rc.kept(TH, &leaves).await;
    assert_eq!(a.nodes.as_ptr(), b.nodes.as_ptr());
    let first = a.all_lines();
    let second = b.all_lines();
    assert_eq!(first.as_ptr(), second.as_ptr());
}

#[tokio::test]
async fn audit_upgrades_visible_legacy_merge_only_once() {
    let r = rig("visible-legacy", 8, StandIn::default()).await;
    let leaves = r.rc.leaves(TH).await;
    let kept = Kept::default();
    let events = Reader::new(&r.hub.store, &kept, &leaves).historical(TH);
    r.hub.commit_many(&events).await.unwrap();
    r.hub
        .commit_many(&[json!({"$":"RecallViewV2","thread":TH,"indexed":true,"parts":[[3,0]],"at":now_s()})])
        .await
        .unwrap();
    let batch = r.rc.batch(TH).await.unwrap();
    assert_eq!(batch.iter().map(|(p, _)| *p).collect::<Vec<_>>(), [(3, 0)]);
    assert_eq!(r.rc.write(TH, batch).await, 1);
    assert!(r.rc.batch(TH).await.is_none());
}

#[tokio::test]
async fn audit_old_references_survive_a_cold_rebuild_and_new_checks_stay_private() {
    let r = rig("legacy-ids", 0, StandIn::default()).await;
    let post = |msg: &str, role: &str, text: &str| json!({"$":"MessagePosted","thread":TH,"msg":msg,"role":role,"text":text,"at":1700000000});
    let wake = crate::bots::uber::restarted_text("upgrade");
    r.hub.commit_many(&[
        post("w1","system",&wake), post("tell:1","assistant","First report"),
        post("a1","assistant","Old answer"),
        json!({"$":"RecallNotedV2","thread":TH,"nodes":[[1,0,"[11/14–11/14] First report about upgrade"]],"at":1700000000}),
        post("w2","system",&wake), post("tell:2","assistant","Second report"),
        post("a2","assistant","Restart check clean"),
        json!({"$":"RecallNotedV2","thread":TH,"nodes":[],"filter":2,"at":1700000000}),
    ]).await.unwrap();
    assert_eq!(r.rc.leaves(TH).await.len(), 4);
    assert!(r.rc.zoom(TH, 2, 1, 0).await.contains("Old answer"));
    assert!(r.rc.zoom(TH, 3, 1, 0).await.contains("Second report"));
}

#[tokio::test]
async fn audit_archived_facts_remain_searchable_on_request() {
    let r = rig("archive-fact", 0, StandIn::default()).await;
    r.hub
        .commit_many(&[
            json!({"$":"MemorySaved","bot":BOT,"key":"pref.layout","kind":"fact","text":"violet","at":1}),
        ])
        .await
        .unwrap();
    for include in [false, true] {
        for tool in ["memory_list", "memory_recall"] {
            let (ok, v) = r
                .bots
                .tool_call_at(
                    TH,
                    tool,
                    &json!({"query":"violet","include_archived":include}),
                    100 * 86400,
                )
                .await;
            assert!(ok);
            assert_eq!(v.as_array().unwrap().len(), usize::from(include));
        }
    }
}

#[test]
fn audit_silent_restart_never_swallows_a_later_turn() {
    for (role, msg, input) in [
        ("user", "t:worker:1", "[Backplane] worker report"),
        ("system", "m2", "[mailroom escalation] decision"),
        ("user", "t:room:r:pause:idle:3", "[Backplane] Swarm idle"),
    ] {
        for new_turn in [false, true] {
            let mut check = Check::default();
            let mut out = vec![];
            let wake = crate::bots::uber::restarted_text("upgrade");
            let answer = if new_turn {
                "Restart check complete. Merged #123."
            } else {
                "Merged #123, blocked on X"
            };
            for (i, row) in [
                json!({"role":"system","msg":"wake","text":wake}),
                json!({"role":role,"msg":msg,"text":input,"turnStart":new_turn}),
                json!({"role":"assistant","msg":"tell:2","text":"A separate report"}),
                json!({"role":"assistant","msg":"a","text":answer}),
            ]
            .into_iter()
            .enumerate()
            {
                let mut event = row;
                event["$"] = json!("MessagePosted");
                leaf_of(i as u32 + 1, &event.to_string(), &mut check, &mut out, false);
            }
            let expected = if msg.starts_with("t:room:") {
                vec![3, 4]
            } else {
                vec![2, 3, 4]
            };
            assert_eq!(
                out.iter().map(|l| l.seq).collect::<Vec<_>>(),
                expected,
                "{msg} {new_turn}"
            );
        }
    }
}

#[tokio::test]
async fn audit_search_keeps_language_suffixes() {
    let r = rig("search-language", 0, StandIn::default()).await;
    for (i, text) in ["C++", "C#", "C"].into_iter().enumerate() {
        r.hub.commit_many(&[json!({"$":"MessagePosted","thread":TH,"msg":format!("m{i}"),"role":"user","text":text,"at":1700000000})]).await.unwrap();
    }
    for (id, query) in ["C++?", "\"C#\""].into_iter().enumerate() {
        let hits = r.rc.search(TH, &json!({"query":query}), 0).await.unwrap();
        assert_eq!(hits.as_array().unwrap().len(), 1);
        assert_eq!(hits[0]["id"], id);
    }
}

#[tokio::test]
async fn audit_invalid_upgrade_is_bounded_without_blocking_other_extracts() {
    let r = rig(
        "upgrade-retries",
        8,
        StandIn {
            drop_first: true,
            ..Default::default()
        },
    )
    .await;
    let leaves = r.rc.leaves(TH).await;
    let events = Reader::new(&r.hub.store, &Kept::default(), &leaves).historical(TH);
    r.hub.commit_many(&events).await.unwrap();
    r.hub
        .commit_many(&[json!({"$":"RecallViewV2","thread":TH,"indexed":true,"parts":[[2,0],[2,1]],"at":now_s()})])
        .await
        .unwrap();
    let key = (TH.to_owned(), (2, 0));
    r.rc.deferred.lock().unwrap().insert(key.clone(), now_s() + 300);
    for _ in 0..TRIES {
        let batch = r.rc.batch(TH).await.unwrap();
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].0, (2, 1));
        r.rc.write(TH, batch).await;
    }
    *r.rc.deferred.lock().unwrap().get_mut(&(TH.to_owned(), (2, 1))).unwrap() = 0;
    assert!(r.rc.batch(TH).await.is_none());
    assert!(r.kept().await.at((2, 1)).is_some());
}
