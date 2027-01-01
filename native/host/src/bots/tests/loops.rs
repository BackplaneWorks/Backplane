//! Closed loops (bots/mail/loops.rs, docs/CLOSED-LOOPS.md) against a real Hub on a temp home: a launch in a turn of the person's ends in one message that answers it.
//! A turn is events the test commits, and the back office's tool calls are the test's. standin.rs has the whole way with an agent.
use super::triage::*;
use super::*;
use crate::bots::mail::{gate::SPACING, loops::{self, Loop, REST, REST_FAILED, STALL}};
use crate::present::replyref;

const DAY: u64 = 86400;
/// The person writes `text`, and the bot's turn on it runs
async fn asks(hub: &Arc<Hub>, chat: &str, msg: &str, text: &str) {
    hub.commit_many(&[json!({"$":"MessagePosted","thread":chat,"msg":msg,"role":"user","text":text,"at":now_s()}), json!({"$":"TurnChanged","thread":chat,"state":"running","at":now_s()})]).await.unwrap();
}
async fn says(hub: &Arc<Hub>, chat: &str, msg: &str, text: &str) {
    hub.commit_many(&[json!({"$":"MessagePosted","thread":chat,"msg":msg,"role":"assistant","text":text,"at":now_s()}), json!({"$":"TurnChanged","thread":chat,"state":"completed","at":now_s()})]).await.unwrap();
}
/// What `thread_launch` commits for a thread it starts (agents/launch.rs); whether a loop is open on it
async fn launch(hub: &Arc<Hub>, bots: &Arc<Bots>, by: &str, id: &str) -> bool {
    let owed = bots.loop_open(by, id, id, false).await; let open = !owed.is_empty();
    hub.commit_many(&[th(id, id), json!({"$":"TurnChanged","thread":id,"state":"running","at":now_s()})].into_iter().chain(owed).collect::<Vec<_>>()).await.unwrap(); settle(bots).await;
    open
}
async fn ends(hub: &Arc<Hub>, bots: &Arc<Bots>, id: &str, state: &str, text: &str) { turn_said(hub, id, state, text).await; settle(bots).await }
async fn after(bots: &Arc<Bots>, s: u64) { settle(bots).await; bots.loops_tick_at(now_s() + s).await; settle(bots).await }
fn open(hub: &Arc<Hub>, id: &str) -> Option<Loop> { loops::parse(&setting_of(hub, &loops::key(id))) }
/// The closing messages in the chat: each one's text and the ids of the messages it answers
fn closings(hub: &Arc<Hub>, chat: &str) -> Vec<(String, Vec<String>)> {
    log(hub).iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == chat && e["role"] == "assistant").filter_map(|e| {
        let raw = setting_of(hub, &replyref::key(chat, e["msg"].as_str().unwrap())); let refs = replyref::parse(&raw); if refs.is_empty() { return None }
        Some((e["text"].as_str().unwrap().to_string(), refs.into_iter().map(|r| r.id).collect())) }).collect()
}
/// The lanes that were asked to close a loop, oldest first
fn asked(hub: &Arc<Hub>) -> Vec<String> { runs(hub).iter().filter(|r| r["mail"].as_str().unwrap_or("").starts_with("loop:")).map(|r| r["thread"].as_str().unwrap().to_string()).collect() }
/// The newest lane, its turn begun
async fn lane(hub: &Arc<Hub>, bots: &Arc<Bots>) -> String { let l = asked(hub).pop().expect("a lane"); running(hub, &l).await; settle(bots).await; l }
async fn close(bots: &Arc<Bots>, lane: &str, id: &str, outcome: &str, text: &str) -> Value { let r = bots.mail_tool(lane, "close_loop", &json!({"thread":id,"outcome":outcome,"text":text})).await; settle(bots).await; json!({"ok":r.0,"said":r.1}) }

#[test] fn the_quote_is_what_the_person_wrote() {
    assert_eq!(loops::quote_of(&crate::bots::reply::wrap("x", "an older one", "Do this\n[attachment: /tmp/a.png]")), "Do this");
    assert_eq!(loops::quote_of(&"é".repeat(400)).chars().count(), loops::QUOTE);
}

#[tokio::test] async fn a_launch_for_the_person_ends_in_one_message_that_answers_theirs() {
    let (hub, bots, rec, _, chat) = uber("loop-one").await;
    asks(&hub, &chat, "m1", "find me a stay\nin June").await;
    assert!(launch(&hub, &bots, &chat, "w1").await);
    let l = open(&hub, "w1").unwrap(); assert_eq!((l.origin.as_str(), l.quote.as_str(), l.chat.as_str()), ("m1", "find me a stay\nin June", chat.as_str()));
    says(&hub, &chat, "a1", "On its way: [w1](backplane://thread/w1)").await;
    // "launched, here is the link" closes nothing, and neither does time while it works
    after(&bots, DAY).await; assert!(open(&hub, "w1").unwrap().end.is_none() && asked(&hub).is_empty() && closings(&hub, &chat).is_empty());
    ends(&hub, &bots, "w1", "completed", "Three stays found.").await;
    after(&bots, REST - 5).await; assert!(asked(&hub).is_empty(), "it rests a little first");
    after(&bots, REST + 1).await; assert_eq!(asked(&hub).len(), 1);
    let ride = rec.rides.lock().unwrap().last().unwrap().clone(); assert!(ride.0 == asked(&hub)[0] && ride.2.contains("find me a stay") && ride.2.contains("Three stays found.") && ride.2.contains("close_loop"), "{ride:?}");
    after(&bots, REST + 30).await; assert_eq!(asked(&hub).len(), 1, "asked once");
    let office = lane(&hub, &bots).await;
    assert_eq!(close(&bots, &office, "w1", "done", "Three stays are ready: [w1](backplane://thread/w1)").await["ok"], true);
    assert_eq!(closings(&hub, &chat), [("Three stays are ready: [w1](backplane://thread/w1)".to_string(), vec!["m1".to_string()])]);
    assert!(open(&hub, "w1").is_none());
    let l = log(&hub); let at = |f: &dyn Fn(&Value) -> bool| l.iter().position(|e| f(e)).unwrap();
    let post = at(&|e| e["$"] == "MessagePosted" && e["text"].as_str().unwrap_or("").starts_with("Three stays are ready")); assert!(at(&|e| e["$"] == "SettingSet" && e["key"].as_str().unwrap().starts_with("reply.msg.")) < post, "never seen without its reference");
    assert_eq!(l[post]["push"]["items"][0]["kind"], "completed");
    // said again, the lane's end, and every later look: nothing more
    assert_eq!(close(&bots, &office, "w1", "done", "Again").await["said"]["state"], "closed already");
    end(&hub, &office, "completed").await; for s in [60, 600, DAY] { after(&bots, s).await }
    assert_eq!((closings(&hub, &chat).len(), asked(&hub).len()), (1, 1));
    // and a report of that end that comes late is no news
    report(&bots, &chat, "w1", "launch", "[Backplane] Launched thread w1 (w1) completed.\nThree stays found.").await; bots.done_tick_at(now_s() + DAY).await; settle(&bots).await;
    assert_eq!(closings(&hub, &chat).len(), 1); assert_eq!(log(&hub).iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["role"] == "assistant").count(), 2);
}

#[tokio::test] async fn threads_of_several_messages_that_end_together_each_answer_their_own() {
    let (hub, bots, _r, _, chat) = uber("loop-many").await;
    asks(&hub, &chat, "m1", "compare the two sensors").await; for t in ["a1", "a2"] { assert!(launch(&hub, &bots, &chat, t).await) } says(&hub, &chat, "r1", "Both are on their way.").await;
    asks(&hub, &chat, "m2", "and book the room").await; assert!(launch(&hub, &bots, &chat, "b1").await); says(&hub, &chat, "r2", "On its way.").await;
    for t in ["a1", "b1", "a2"] { ends(&hub, &bots, t, "completed", "Done.").await }
    after(&bots, REST + 1).await; let ls = asked(&hub); assert_eq!(ls.len(), 2, "one for each of the person's messages");
    for l in &ls { running(&hub, l).await } settle(&bots).await;
    for (l, t) in [(&ls[0], "a1"), (&ls[1], "b1"), (&ls[0], "a2")] { assert_eq!(close(&bots, l, t, "done", &format!("{t} is done")).await["ok"], true) }
    let first = closings(&hub, &chat); assert_eq!(first.len(), 1, "two at once would be a flood: {first:?}");
    after(&bots, SPACING + 1).await; let all = closings(&hub, &chat); assert_eq!(all.len(), 2, "{all:?}");
    for (text, refs) in &all { let m = if text.contains("b1 is done") { "m2" } else { "m1" }; assert_eq!(refs, &[m.to_string()], "{text}"); if m == "m1" { assert!(text.contains("a1 is done") && text.contains("a2 is done"), "{text}") } else { assert!(!text.contains("a1") && !text.contains("a2"), "{text}") } }
    after(&bots, DAY).await; assert_eq!(closings(&hub, &chat).len(), 2); for t in ["a1", "a2", "b1"] { assert!(open(&hub, t).is_none(), "{t}") }
}

#[tokio::test] async fn a_turn_the_person_did_not_start_opens_no_loop_and_nobody_else_s_launch_does() {
    let (hub, bots, _r, _, chat) = uber("loop-none").await;
    hub.commit_many(&[json!({"$":"MessagePosted","thread":chat,"msg":"s0","role":"system","text":"You were restarted","at":1}), json!({"$":"TurnChanged","thread":chat,"state":"running","at":1})]).await.unwrap();
    assert!(!launch(&hub, &bots, &chat, "w0").await, "the person has written nothing at all"); says(&hub, &chat, "r0", "").await;
    asks(&hub, &chat, "m1", "good morning").await; says(&hub, &chat, "r1", "Good morning.").await;
    for (msg, text) in [("s1", "[Backplane] Launched thread w9 completed."), ("s2", "[mail r1] routine")] {
        asks(&hub, &chat, msg, text).await; assert!(!launch(&hub, &bots, &chat, &format!("w-{msg}")).await, "{text}: their last message did not ask for this"); says(&hub, &chat, &format!("r-{msg}"), "").await;
    }
    asks(&hub, &chat, "m2", "look into the fan noise").await;
    assert!(launch(&hub, &bots, &chat, "w1").await); assert_eq!(open(&hub, "w1").unwrap().origin, "m2");
    // a thread the launched one starts, and one of another thread of the person's, are not the person's to hear of
    assert!(!launch(&hub, &bots, "w1", "w1-child").await); hub.commit(&th("mine", "mine")).await.unwrap(); assert!(!launch(&hub, &bots, "mine", "w2").await);
    for t in ["w0", "w-s1", "w-s2", "w1-child", "w2"] { ends(&hub, &bots, t, "completed", "Done.").await }
    after(&bots, DAY).await; assert!(asked(&hub).is_empty() && closings(&hub, &chat).is_empty() && open(&hub, "w1").is_some());
}

#[tokio::test] async fn an_answer_in_the_chat_closes_it_and_nothing_follows() {
    let (hub, bots, _r, _, chat) = uber("loop-chat").await;
    asks(&hub, &chat, "m1", "find me a stay").await; launch(&hub, &bots, &chat, "w1").await; launch(&hub, &bots, &chat, "w2").await; says(&hub, &chat, "r1", "On its way: [w1](backplane://thread/w1)").await;
    asks(&hub, &chat, "m2", "how is it going?").await;
    let at_work = bots.loops_block(&chat).await; assert!(at_work.contains("backplane://thread/w1") && at_work.contains("at work") && at_work.contains("find me a stay"), "{at_work}");
    says(&hub, &chat, "r2", "Still at it: [w1](backplane://thread/w1)").await; settle(&bots).await; assert!(open(&hub, "w1").is_some(), "a status of work that goes on closes nothing");
    ends(&hub, &bots, "w1", "completed", "Three stays found.").await; ends(&hub, &bots, "w2", "completed", "Two flights found.").await;
    // the person asks for status, and the turn that is shown the end tells them of one of the two
    asks(&hub, &chat, "m3", "and now?").await; let owed = bots.loops_block(&chat).await; assert!(owed.contains("(backplane://thread/w1) done") || owed.contains("w1) done"), "{owed}");
    after(&bots, REST + 5).await; assert!(asked(&hub).is_empty(), "the bot is answering them");
    says(&hub, &chat, "r3", "Done, three stays: [w1](backplane://thread/w1)").await; settle(&bots).await;
    assert_eq!(closings(&hub, &chat), [("Done, three stays: [w1](backplane://thread/w1)".to_string(), vec!["m1".to_string()])], "it answers the message that asked for the work");
    assert!(open(&hub, "w1").is_none()); assert!(open(&hub, "w2").is_some(), "the other was not told of");
    after(&bots, REST + 5).await; assert_eq!(asked(&hub).len(), 1); assert!(!setting_of(&hub, &format!("mail.private.note.{}", asked(&hub)[0])).contains("thread: w1"));
    assert!(bots.loops_block("some-other-thread").await.is_empty());
}

#[tokio::test] async fn one_answer_can_close_loops_of_several_messages() {
    let (hub, bots, _r, _, chat) = uber("loop-both").await;
    for (m, t) in [("m1", "w1"), ("m2", "w2")] { asks(&hub, &chat, m, &format!("please do {t}")).await; launch(&hub, &bots, &chat, t).await; says(&hub, &chat, &format!("r-{t}"), "On its way.").await; ends(&hub, &bots, t, "completed", "Done.").await }
    asks(&hub, &chat, "m3", "all done?").await; bots.loops_block(&chat).await;
    says(&hub, &chat, "r3", "Yes: [w1](backplane://thread/w1) and [w2](backplane://thread/w2).").await; settle(&bots).await;
    let c = closings(&hub, &chat); assert_eq!(c.len(), 1); assert_eq!(c[0].1, ["m1", "m2"]);
    after(&bots, DAY).await; assert!(asked(&hub).is_empty() && closings(&hub, &chat).len() == 1);
}

#[tokio::test] async fn half_done_and_sent_on_stays_open_until_it_really_ends() {
    let (hub, bots, _r, _, chat) = uber("loop-on").await;
    asks(&hub, &chat, "m1", "land the fix").await; launch(&hub, &bots, &chat, "w1").await; says(&hub, &chat, "r1", "On its way.").await;
    ends(&hub, &bots, "w1", "completed", "Wrote it, not landed.").await; after(&bots, REST + 1).await; let office = lane(&hub, &bots).await;
    // the lane sends it on; it has not begun when the lane ends
    bots.loop_touched(&office, "thread_send", "w1").await; settle(&bots).await; assert!(open(&hub, "w1").unwrap().end.is_none());
    end(&hub, &office, "completed").await; settle(&bots).await; assert!(closings(&hub, &chat).is_empty());
    running(&hub, "w1").await; settle(&bots).await; after(&bots, DAY).await; assert!(closings(&hub, &chat).is_empty() && asked(&hub).len() == 1);
    assert!(bots.loops_block(&chat).await.contains("at work"));
    ends(&hub, &bots, "w1", "completed", "Landed.").await; after(&bots, REST + 1).await; assert_eq!(asked(&hub).len(), 2, "asked again at the new end");
    let office = lane(&hub, &bots).await; assert_eq!(close(&bots, &office, "w1", "done", "The fix is in.").await["ok"], true); assert_eq!(closings(&hub, &chat).len(), 1);
}

#[tokio::test] async fn sent_on_and_never_started_ends_as_it_was() {
    let (hub, bots, _r, _, chat) = uber("loop-stuck").await;
    asks(&hub, &chat, "m1", "land the fix").await; launch(&hub, &bots, &chat, "w1").await; says(&hub, &chat, "r1", "On its way.").await;
    ends(&hub, &bots, "w1", "completed", "Wrote it.").await; bots.loop_touched(&chat, "thread_send", "w1").await; settle(&bots).await;
    after(&bots, REST + 1).await; assert!(asked(&hub).is_empty(), "it was sent on");
    after(&bots, loops::SENT + 1).await; assert!(open(&hub, "w1").unwrap().end.is_some());
}

#[tokio::test] async fn a_lane_that_closes_nothing_leaves_it_to_the_hub() {
    for (name, how) in [("loop-silent", "completed"), ("loop-lanefail", "failed"), ("loop-stall", "")] {
        let (hub, bots, rec, _, chat) = uber(name).await;
        asks(&hub, &chat, "m1", "find me a stay").await; launch(&hub, &bots, &chat, "w1").await; says(&hub, &chat, "r1", "On its way.").await;
        ends(&hub, &bots, "w1", "completed", "Three stays found.").await; after(&bots, REST + 1).await; let office = lane(&hub, &bots).await;
        if how.is_empty() { after(&bots, STALL).await; assert!(closings(&hub, &chat).is_empty()); after(&bots, REST + STALL + 2).await } else { ends(&hub, &bots, &office, how, "").await; after(&bots, REST + 2).await }
        let c = closings(&hub, &chat); assert_eq!(c.len(), 1, "{name}: {c:?}"); assert!(c[0].0.contains("w1") && c[0].0.contains("Three stays found."), "{c:?}"); assert_eq!(c[0].1, ["m1"]);
        // the lane wakes up after all
        assert_eq!(close(&bots, &office, "w1", "done", "Late.").await["said"]["state"], "closed already"); end(&hub, &office, "completed").await;
        after(&bots, DAY).await; assert_eq!((closings(&hub, &chat).len(), asked(&hub).len()), (1, 1), "{name}");
        assert!(!rec.rides.lock().unwrap().iter().any(|r| r.0 == chat), "{name}: no turn in the person's conversation");
    }
}

/// A heading, a line that leads to a list, and the list: a tell of such a report once stopped at the line
#[tokio::test] async fn the_hubs_own_closing_is_never_cut_before_a_list() {
    let (hub, bots, _r, _, chat) = uber("loop-shape").await;
    asks(&hub, &chat, "m1", "make the viewers easier").await; launch(&hub, &bots, &chat, "w1").await; says(&hub, &chat, "r1", "On its way.").await;
    ends(&hub, &bots, "w1", "completed", "The viewer modes are on the test channel.\n\n## What you get\nEvery viewer has buttons, and the active one is highlighted:\n- **Move:** the finger moves the view.\n- **Select:** tap a part.\n\n## Before you try it\n- **Hub:** it needs an update.").await;
    after(&bots, REST + 1).await; let office = lane(&hub, &bots).await; end(&hub, &office, "completed").await; after(&bots, REST + 2).await;
    let c = closings(&hub, &chat); assert_eq!(c.len(), 1, "{c:?}"); for w in ["highlighted:\n\n- **Move:** the finger moves the view.\n- **Select:** tap a part.", "**Before you try it**\n\n- **Hub:** it needs an update."] { assert!(c[0].0.contains(w), "{}", c[0].0) }
}

/// Whose turn it is stands in the log: a worker's report that joins the person's turn leaves it theirs, one that begins a turn does not
#[tokio::test] async fn a_report_that_joins_the_persons_turn_leaves_it_theirs() {
    for (name, person) in [("loop-joined", true), ("loop-began", false)] {
        let (hub, bots, _r, _, chat) = uber(name).await; asks(&hub, &chat, "m1", "find me a stay").await;
        hub.commit_many(&[json!({"$":"MessagePosted","thread":chat,"msg":"a1","role":"assistant","text":"Checking.","at":now_s()}),
            json!({"$":"MessagePosted","thread":chat,"msg":"launch:t7:1","role":"system","text":"[Backplane] Launched thread \"x\" (t7) completed.","personTurn":person,"at":now_s()})]).await.unwrap();
        assert_eq!(launch(&hub, &bots, &chat, "w1").await, person, "{name}"); if person { assert_eq!(open(&hub, "w1").unwrap().origin, "m1") }
    }
}

#[tokio::test] async fn every_way_a_thread_can_end_is_told() {
    let (hub, bots, _r, _, chat) = uber("loop-ways").await;
    let pol = crate::statehost::start_unshared((*hub).clone()); while !pol.booted() { tokio::time::sleep(std::time::Duration::from_millis(20)).await } // what knows that a thread is settled
    for (i, way) in ["failed", "interrupted", "deleted", "settled", "archived", "never"].iter().enumerate() {
        let t = format!("w{i}"); asks(&hub, &chat, &format!("m{i}"), way).await;
        if *way == "never" { let ev = bots.loop_open(&chat, &t, &t, false).await; hub.commit_many(&[th(&t, &t)].into_iter().chain(ev).collect::<Vec<_>>()).await.unwrap(); } else { launch(&hub, &bots, &chat, &t).await; }
        says(&hub, &chat, &format!("r{i}"), "On its way.").await;
        match *way {
            "deleted" => { hub.commit(&json!({"$":"ThreadDeleted","id":t,"at":now_s()})).await.unwrap(); }
            "failed" => end(&hub, &t, "failed").await,
            "interrupted" => end(&hub, &t, "interrupted").await,
            "settled" => { end(&hub, &t, "idle").await; hub.commit(&json!({"$":"ThreadSettled","id":t,"manual":true,"at":now_s()})).await.unwrap(); }
            "archived" => { end(&hub, &t, "idle").await; hub.commit(&json!({"$":"ThreadArchived","id":t,"archived":true,"at":now_s()})).await.unwrap(); }
            _ => {}
        }
        settle(&bots).await;
    }
    after(&bots, REST_FAILED - 10).await; assert!(asked(&hub).is_empty(), "an end like this is often none, so it rests longer");
    // nobody in the back office: the hub says each of them, one message at a time
    for k in 1..60 { after(&bots, loops::UNKNOWN + k * (SPACING + 1)).await; for l in asked(&hub) { end(&hub, &l, "completed").await } }
    let c = closings(&hub, &chat); let got = |i: usize| { let m = format!("m{i}"); let v: Vec<&String> = c.iter().filter(|x| x.1 == [m.clone()]).map(|x| &x.0).collect(); assert_eq!(v.len(), 1, "{m}: {c:?}"); v[0].clone() };
    assert!(got(0).contains("**w0** failed")); assert!(got(1).contains("was stopped") && got(1).contains("before it finished"));
    assert!(got(2).contains("deleted"), "{}", got(2)); for i in [3, 4] { assert!(got(i).contains("**w") && got(i).contains("stopped"), "{}", got(i)) } assert!(got(5).contains("never started"), "{}", got(5));
}

#[tokio::test] async fn what_waits_for_the_person_or_runs_again_is_not_an_end() {
    let (hub, bots, _r, _, chat) = uber("loop-wait").await;
    asks(&hub, &chat, "m1", "order the parts").await; launch(&hub, &bots, &chat, "w1").await; says(&hub, &chat, "r1", "On its way.").await;
    hub.commit(&json!({"$":"AskOpened","id":"q1","thread":"w1","kind":"question","tool":"AskUserQuestion","detail":"Which one?","options":"","at":now_s()})).await.unwrap(); settle(&bots).await;
    after(&bots, DAY).await; assert!(open(&hub, "w1").unwrap().end.is_none() && asked(&hub).is_empty(), "it asks: that is no end");
    hub.commit(&json!({"$":"AskClosed","id":"q1","answer":"this","at":now_s()})).await.unwrap(); end(&hub, "w1", "failed").await; settle(&bots).await; assert!(open(&hub, "w1").unwrap().end.is_some());
    running(&hub, "w1").await; after(&bots, 1).await; assert!(open(&hub, "w1").unwrap().end.is_none(), "it runs again");
    after(&bots, DAY).await; assert!(asked(&hub).is_empty() && closings(&hub, &chat).is_empty());
}

#[tokio::test] async fn close_loop_is_refused_where_it_would_be_wrong_and_tell_person_does_not_say_it_too() {
    let (hub, bots, _r, _, chat) = uber("loop-guards").await;
    asks(&hub, &chat, "m1", "find me a stay").await; for t in ["w1", "w2"] { launch(&hub, &bots, &chat, t).await; } says(&hub, &chat, "r1", "On its way: [w1](backplane://thread/w1)").await;
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await; // times are whole seconds: the end is after r1
    ends(&hub, &bots, "w1", "completed", "Three stays found.").await; after(&bots, REST + 1).await; let office = lane(&hub, &bots).await;
    for (who, t, o, x) in [(chat.as_str(), "w1", "done", "x"), (&office, "w2", "done", "x"), (&office, "w1", "finished", "x"), (&office, "w1", "done", ""), (&office, "w1", "done", &"x".repeat(4001))] { assert_eq!(close(&bots, who, t, o, x).await["ok"], false, "{t} {o}") }
    let r = bots.mail_tool(&office, "close_loop", &json!({"thread":"w1","outcome":"done","said":"r1"})).await; assert!(!r.0, "said before it ended: {r:?}");
    let r = bots.mail_tool(&office, "tell_person", &json!({"text":"Three stays are ready.","key":"k","kind":"completed","ref":"thread:w1"})).await; assert!(!r.0 && r.1["error"].as_str().unwrap().contains("close_loop"), "{r:?}");
    assert!(closings(&hub, &chat).is_empty());
    // the bot had said it, without a link
    says(&hub, &chat, "r2", "Your stays are ready.").await; settle(&bots).await; assert!(open(&hub, "w1").is_some());
    let r = bots.mail_tool(&office, "close_loop", &json!({"thread":"backplane://thread/w1","outcome":"done","said":"r2"})).await; assert!(r.0, "{r:?}"); settle(&bots).await;
    assert_eq!(closings(&hub, &chat), [("Your stays are ready.".to_string(), vec!["m1".to_string()])]); assert!(open(&hub, "w1").is_none() && open(&hub, "w2").is_some());
}

#[tokio::test] async fn blocked_goes_at_once_and_a_report_makes_no_second_card() {
    let (hub, bots, _r, bub, chat) = uber("loop-blocked").await;
    hub.commit(&json!({"$":"SettingSet","key":crate::bots::mail::gate::last_key(&bub),"value":now_s().to_string(),"at":now_s()})).await.unwrap();
    asks(&hub, &chat, "m1", "ship it").await; launch(&hub, &bots, &chat, "w1").await; launch(&hub, &bots, &chat, "w2").await; says(&hub, &chat, "r1", "On its way.").await;
    for t in ["w1", "w2"] { ends(&hub, &bots, t, "completed", "Waiting for a login.").await; report(&bots, &chat, t, "launch", &format!("[Backplane] Launched thread {t} ({t}) completed.\nWaiting for a login.")).await } settle(&bots).await;
    bots.done_tick_at(now_s() + REST + 1).await; settle(&bots).await; assert_eq!(lanes(&hub, &bub).len(), 1, "one lane for the message, and none for the reports"); let office = lane(&hub, &bots).await;
    close(&bots, &office, "w1", "blocked", "Sign in to the shop, please.").await; close(&bots, &office, "w2", "done", "Packed.").await; after(&bots, 1).await;
    let c = closings(&hub, &chat); assert_eq!(c.len(), 1, "{c:?}"); assert!(c[0].0.find("Sign in").unwrap() < c[0].0.find("Packed").unwrap());
    after(&bots, DAY).await; bots.done_tick_at(now_s() + DAY).await; settle(&bots).await; assert_eq!((closings(&hub, &chat).len(), lanes(&hub, &bub).len()), (1, 1));
}

#[tokio::test] async fn the_reference_outlives_the_message_it_names() {
    let (hub, bots, _r, _, chat) = uber("loop-gone").await;
    asks(&hub, &chat, "m1", "find me a stay").await; launch(&hub, &bots, &chat, "w1").await; says(&hub, &chat, "r1", "On its way.").await;
    hub.commit(&json!({"$":"MessageDeleted","thread":chat,"msg":"m1","at":now_s()})).await.unwrap(); ends(&hub, &bots, "w1", "completed", "Three stays found.").await;
    after(&bots, REST + 1).await; let office = lane(&hub, &bots).await; close(&bots, &office, "w1", "done", "Ready.").await;
    let msg = log(&hub).iter().rev().find(|e| e["$"] == "MessagePosted" && e["text"] == "Ready.").unwrap()["msg"].as_str().unwrap().to_string();
    assert_eq!(replyref::parse(&setting_of(&hub, &replyref::key(&chat, &msg))), [replyref::Ref { id: "m1".into(), quote: "find me a stay".into() }]);
}

#[tokio::test] async fn a_restart_at_any_point_loses_none_and_doubles_none() {
    // each step of the way, the hub ends and another starts on its log
    let (mut hub, mut bots, _, _, chat) = uber("loop-restart").await; let mut keep = vec![];
    let text = |h: &Arc<Hub>| log(h).iter().map(|e| format!("{e}\n")).collect::<String>();
    // (a start follows nothing that was there before it: the line gives the test its "done")
    macro_rules! again { ($n:expr) => {{ let l = text(&hub); let (h, b, _r) = start(&format!("parity-loop-restart-{}", $n), &l).await; keep.push((std::mem::replace(&mut hub, h), std::mem::replace(&mut bots, b))); hub.commit(&json!({"$":"SettingSet","key":"test.started","value":$n.to_string(),"at":now_s()})).await.unwrap(); settle(&bots).await; }} }
    asks(&hub, &chat, "m1", "find me a stay").await; launch(&hub, &bots, &chat, "w1").await; says(&hub, &chat, "r1", "On its way.").await;
    again!(1); assert_eq!(open(&hub, "w1").unwrap().origin, "m1", "the record came with the launch");
    ends(&hub, &bots, "w1", "completed", "Three stays found.").await; again!(2); after(&bots, REST + 1).await; assert_eq!(asked(&hub).len(), 1);
    again!(3); after(&bots, REST + 2).await; assert_eq!(asked(&hub).len(), 1, "not asked twice");
    // the closing is written down and waits behind another message when the hub ends
    hub.commit(&json!({"$":"SettingSet","key":crate::bots::mail::gate::last_key(&bots.world().await.uber_bot()),"value":(now_s()).to_string(),"at":now_s()})).await.unwrap();
    let office = lane(&hub, &bots).await; assert_eq!(close(&bots, &office, "w1", "done", "Ready.").await["ok"], true); assert!(closings(&hub, &chat).is_empty());
    again!(4); after(&bots, SPACING + 1).await; assert_eq!(closings(&hub, &chat), [("Ready.".to_string(), vec!["m1".to_string()])]);
    again!(5); for s in [1, DAY] { after(&bots, s).await } assert_eq!((closings(&hub, &chat).len(), asked(&hub).len()), (1, 1));
}

#[tokio::test] async fn a_lane_that_starts_another_thread_hands_the_loop_on() {
    let (hub, bots, _r, _, chat) = uber("loop-hand").await;
    asks(&hub, &chat, "m1", "find me a stay").await; launch(&hub, &bots, &chat, "w1").await; says(&hub, &chat, "r1", "On its way.").await;
    ends(&hub, &bots, "w1", "completed", "The site is down.").await; after(&bots, REST + 1).await; let office = lane(&hub, &bots).await;
    assert!(launch(&hub, &bots, &office, "w2").await); assert!(open(&hub, "w1").is_none()); assert_eq!(open(&hub, "w2").unwrap().origin, "m1");
    // and a thread that never came leaves the old loop open
    ends(&hub, &bots, "w2", "completed", "Also down.").await; end(&hub, &office, "completed").await; after(&bots, REST + 1).await; let office = lane(&hub, &bots).await;
    let ev = bots.loop_open(&office, "w3", "w3", false).await; hub.commit_many(&ev).await.unwrap(); settle(&bots).await; bots.loop_drop("w3").await; settle(&bots).await;
    assert!(open(&hub, "w3").is_none() && open(&hub, "w2").unwrap().end.is_some());
    close(&bots, &office, "w2", "failed", "Both sites are down.").await; after(&bots, SPACING + 1).await; assert_eq!(closings(&hub, &chat).len(), 1);
}

#[tokio::test] async fn a_launch_that_waits_for_its_machine_keeps_its_loop() {
    let (hub, bots, _r, _, chat) = uber("loop-held").await;
    asks(&hub, &chat, "m1", "build it on the desktop").await;
    for l in ["L~launch-1", "L~launch-2"] { let ev = bots.loop_open(&chat, l, "Build", true).await; assert_eq!(ev.len(), 1); hub.commit_many(&ev).await.unwrap(); } settle(&bots).await; says(&hub, &chat, "r1", "It waits for the desktop.").await;
    after(&bots, 60).await; assert!(open(&hub, "L~launch-1").unwrap().end.is_none());
    bots.loop_started("L~launch-1", "L~t7", "Build the board").await; settle(&bots).await;
    assert!(open(&hub, "L~launch-1").is_none()); let l = open(&hub, "L~t7").unwrap(); assert_eq!((l.origin.as_str(), l.title.as_str(), l.held), ("m1", "Build the board", false));
    // the other was refused there
    report(&bots, &chat, "L~launch-2", "launch", "[Backplane] The launch on desk was refused: no such project.").await; settle(&bots).await;
    let l = open(&hub, "L~launch-2").unwrap(); assert!(l.refused.contains("no such project"), "{l:?}"); after(&bots, 1).await; assert_eq!(open(&hub, "L~launch-2").unwrap().end.unwrap().word, "failed");
}

#[tokio::test] async fn a_chat_that_is_gone_owes_nobody() {
    let (hub, bots, _r, _, chat) = uber("loop-nochat").await;
    asks(&hub, &chat, "m1", "find me a stay").await; launch(&hub, &bots, &chat, "w1").await; says(&hub, &chat, "r1", "On its way.").await;
    hub.commit(&json!({"$":"ThreadDeleted","id":chat,"at":now_s()})).await.unwrap(); ends(&hub, &bots, "w1", "completed", "Done.").await; after(&bots, DAY).await;
    assert!(open(&hub, "w1").is_none() && asked(&hub).is_empty());
}
