//! The finished paragraphs of a reply being written, on the phone data socket (live.rs). No agent runs: the text is given to the hub as an agent's is.
use super::*;
use super::super::live::PACE;

/// A client that asked, as the web and phone apps are to keep it: the rows apart from the entries, each frame one change of state.
struct App { ws: Ws, sub: u64, rows: Vec<(String, String)>, said: Vec<String>, at: Vec<Instant>, frames: Vec<Value> }
use std::time::Instant;
impl App {
    async fn new(port: u16, m: &str, mut p: Value) -> App {
        let mut ws = open(port, "&enc=json").await; next(&mut ws).await; p["paras"] = json!(1);
        let r = ask(&mut ws, 1, m, p).await["result"].clone();
        let mut a = App { ws, sub: r["sub"].as_u64().unwrap(), rows: vec![], said: vec![], at: vec![], frames: vec![] };
        a.rows = r["paras"].as_array().unwrap_or_else(|| panic!("asked, so answered: {r}")).iter().map(|x| (s(x, "id").into(), s(x, "text").into())).collect();
        a.said = r["entries"].as_array().into_iter().flatten().filter(|e| e["kind"] == "assistant").map(|e| s(e, "text").into()).collect(); a.whole(); a
    }
    async fn sub(port: u16) -> App { App::new(port, "subscribe", json!({"topic":"thread","thread":"t1"})).await }
    fn keep(&mut self, ids: &Value) { if let Some(ids) = ids.as_array() { self.rows.retain(|(id, _)| ids.contains(&json!(id))) } }
    /// No text stands twice: a row that is the start of a message in the thread.
    fn whole(&self) { for (_, t) in &self.rows { assert!(!self.said.iter().any(|m| m.starts_with(t.as_str())), "twice: {t:?} beside {:?}", self.said) } }
    fn take(&mut self, v: Value) {
        assert_ne!(v["k"], "text");
        match s(&v, "k") {
            "paras" => {
                assert_eq!((v["sub"].as_u64(), s(&v, "thread")), (Some(self.sub), "t1")); assert!(v["seq"].is_null() || v["id"].is_null(), "{v}");
                if v["id"].is_string() { self.at.push(Instant::now()) }
                self.keep(&v["ids"]); let id = s(&v, "id");
                if let Some(t) = v["text"].as_str() { match self.rows.iter_mut().find(|(x, _)| x == id) { Some(r) => r.1 = t.into(), None => self.rows.push((id.into(), t.into())) } }
                if let Some(t) = v["append"].as_str() { self.rows.iter_mut().find(|(x, _)| x == id).unwrap_or_else(|| panic!("more of a row it does not hold: {v}")).1.push_str(t) }
            }
            "entry" if v["entry"]["kind"] == "assistant" => { assert!(v["paras"].is_array(), "{v}"); self.said.push(s(&v["entry"], "text").into()); self.keep(&v["paras"]) }
            "entry" => assert!(v.get("paras").is_none(), "{v}"),
            _ => {}
        }
        self.whole(); self.frames.push(v);
    }
    async fn step(&mut self) -> Value { let v = next(&mut self.ws).await; self.take(v.clone()); v }
    async fn until(&mut self, why: &str, f: impl Fn(&App) -> bool) { let end = Instant::now() + Duration::from_secs(10); while !f(self) { assert!(Instant::now() < end, "{why}: {:?}", self.rows); self.step().await; } }
    async fn shows(&mut self, want: &[&str]) { self.until(&format!("to show {want:?}"), |a| a.rows.iter().map(|r| r.1.as_str()).eq(want.iter().copied())).await }
    /// Nothing about paragraphs comes in `ms`.
    async fn quiet(&mut self, ms: u64) {
        let end = tokio::time::Instant::now() + Duration::from_millis(ms);
        while let Ok(m) = tokio::time::timeout_at(end, self.ws.next()).await { let Message::Text(t) = m.unwrap().unwrap() else { continue }; let v: Value = serde_json::from_str(t.as_str()).unwrap(); assert_ne!(v["k"], "paras", "{v}"); if v["t"] != "hb" { self.take(v) } }
    }
}
fn said(id: &str, text: &str) -> Value { json!({"$":"MessagePosted","thread":"t1","msg":id,"role":"assistant","text":text,"at":1700000200}) }
fn turn(state: &str) -> Value { json!({"$":"TurnChanged","thread":"t1","state":state,"at":1700000100}) }

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_reply_shows_paragraph_by_paragraph_and_its_message_takes_their_place_in_one_push() {
    let (hub, port) = up("live-steps").await; let mut a = App::sub(port).await; assert!(a.rows.is_empty());
    hub.commit(&turn("running")).await.unwrap();
    hub.live_delta("t1", "One.").await.unwrap(); a.quiet(400).await; assert!(a.rows.is_empty(), "an unfinished paragraph is not sent");
    hub.live_delta("t1", "\n\nTwo.").await.unwrap(); a.shows(&["One."]).await;
    hub.live_delta("t1", "\n\nThree").await.unwrap(); let v = a.step().await; assert_eq!((v["k"].as_str(), v["append"].as_str()), (Some("paras"), Some("\n\nTwo.")), "only what is new: {v}"); assert!(v.get("text").is_none());
    assert_eq!(a.rows[0].1, "One.\n\nTwo.");
    hub.live_end("t1").await.unwrap(); a.quiet(300).await; assert_eq!(a.rows.len(), 1, "until its message");
    // the next reply begins before this one's message is in
    hub.live_delta("t1", "Later.\n\nx").await.unwrap(); a.shows(&["One.\n\nTwo.", "Later."]).await; let later = a.rows[1].0.clone();
    hub.commit(&said("m20", "One.\n\nTwo.\n\nThree")).await.unwrap();
    let v = loop { let v = a.step().await; assert_ne!(v["k"], "paras", "in the message's own push: {v}"); if v["k"] == "entry" { break v } };
    assert_eq!(v["paras"], json!([later])); a.shows(&["Later."]).await;
    hub.live_end("t1").await.unwrap(); hub.commit(&said("m21", "Later.\n\nxyz")).await.unwrap(); a.shows(&[]).await;
    assert_eq!(a.said, ["One.\n\nTwo.\n\nThree", "Later.\n\nxyz"]);
}

/// `thread.entries` with `paras: 1` (the phone's voice asks it): the paragraphs or their message, never both and never neither, and how the turn stands.
/// Nothing else of the thread changes: it stays unread, and the page is what one that does not ask gets.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_page_that_asks_holds_the_paragraphs_or_their_message() {
    let (hub, port) = up("live-page").await; let mut ws = open(port, "&enc=json").await; next(&mut ws).await;
    let lines = hub.store.len();
    let p = ask(&mut ws, 1, "thread.entries", json!({"thread":"t1","paras":1})).await["result"].clone(); assert_eq!(p["paras"], json!([])); assert_eq!(hub.store.len(), lines, "a look writes nothing, so the thread stays unread");
    hub.commit(&turn("running")).await.unwrap(); hub.live_delta("t1", "One.\n\nTwo.\n\nThree").await.unwrap();
    let p = ask(&mut ws, 2, "thread.entries", json!({"thread":"t1","paras":1})).await["result"].clone();
    assert_eq!((p["paras"][0]["text"].as_str(), p["paras"].as_array().unwrap().len(), p["turn"].as_str()), (Some("One.\n\nTwo."), 1, Some("running")), "{p}");
    let mut same = p.clone(); let o = same.as_object_mut().unwrap(); o.shift_remove("paras"); o.shift_remove("turn");
    assert_eq!(ask(&mut ws, 3, "thread.entries", json!({"thread":"t1"})).await["result"], same, "one that does not ask");
    let old = ask(&mut ws, 4, "thread.entries", json!({"thread":"t1","paras":1,"before":"2"})).await["result"].clone(); assert!(old.get("paras").is_none(), "an older page has none: {old}");
    // looks while the messages are posted
    let h = hub.clone();
    let write = tokio::spawn(async move { for i in 0..60 { h.live_end("t1").await.unwrap(); h.commit(&said(&format!("p{i}"), if i == 0 { "One.\n\nTwo.\n\nThree".into() } else { format!("Text {i}.\n\nend") }.as_str())).await.unwrap(); h.live_delta("t1", &format!("Text {}.\n\nend", i + 1)).await.unwrap(); } });
    let (mut n, mut most, mut stood) = (10, -1, -1);
    while !write.is_finished() || n < 40 {
        n += 1; let p = ask(&mut ws, n, "thread.entries", json!({"thread":"t1","paras":1,"limit":3})).await["result"].clone();
        let (es, rows) = (p["entries"].as_array().unwrap(), p["paras"].as_array().unwrap());
        let last = es.iter().rev().find(|e| e["kind"] == "assistant").and_then(|e| s(e, "id").strip_prefix('p')?.parse::<i64>().ok()).unwrap_or(-1);
        let row = rows.iter().map(|r| s(r, "text")).filter_map(|t| if t.starts_with("One.") { Some(0) } else { t.strip_prefix("Text ")?.strip_suffix('.')?.parse::<i64>().ok() }).collect::<Vec<_>>();
        // between the message and the next reply's first word there is no row
        assert!(row.is_empty() || row == [last + 1], "row {row:?} beside message {last}"); assert!(last >= most, "{last} after {most}"); most = last;
        // what stood as a row is there still, as a row or as its message
        assert!(last >= stood || row == [stood], "row {stood} is gone and message {last} is the last"); stood = stood.max(row.first().copied().unwrap_or(-1));
    }
    write.await.unwrap();
    hub.commit(&turn("interrupted")).await.unwrap();
    let p = ask(&mut ws, n + 1, "thread.entries", json!({"thread":"t1","paras":1})).await["result"].clone(); assert_eq!((&p["paras"], p["turn"].as_str()), (&json!([]), Some("interrupted")));
}

/// A client that does not ask gets byte for byte what it gets from a hub where no word of a reply is known before its message, also while another client asks.
/// And what the one that asks gets more is `paras` alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_client_that_does_not_ask_gets_the_same_bytes_as_ever() {
    async fn raw(ws: &mut Ws) -> String { loop { let m = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.expect("a frame in time").unwrap().unwrap(); if let Message::Text(t) = m { if !t.as_str().contains("\"t\":\"hb\"") { return t.as_str().to_string() } } } }
    async fn run(name: &str, live: bool) -> (Vec<String>, Vec<Value>) {
        let (hub, port) = up(name).await; let mut ws = open(port, "&enc=json").await; raw(&mut ws).await;
        let mut got = vec![]; let mut app = if live { Some(App::sub(port).await) } else { None };
        let steps: Vec<(&str, Value)> = vec![("", turn("running")), ("One.\n\nTwo.\n\nThree", said("m20", "One.\n\nTwo.\n\nThree")), ("", json!({"$":"ActivityLogged","thread":"t1","act":"a9","tone":"tool","kind":"Bash","summary":"pwd","at":1700000201})),
            ("Four.\n\nFive", said("m21", "Four.\n\nFive")), ("Lost.\n\nSix", turn("idle"))];
        ws.send(Message::Text(json!({"id":1,"m":"subscribe","p":{"topic":"thread","thread":"t1"}}).to_string().into())).await.unwrap(); got.push(raw(&mut ws).await);
        for (i, (text, line)) in steps.iter().enumerate() {
            if live && !text.is_empty() { hub.live_delta("t1", text).await.unwrap(); let a = app.as_mut().unwrap(); a.until("shown", |a| a.rows.len() == 1).await; hub.live_end("t1").await.unwrap(); }
            // opened again mid-reply: the same page with the same hashes
            if i == 3 { ws.send(Message::Text(json!({"id":2,"m":"thread.open","p":{"thread":"t1"}}).to_string().into())).await.unwrap(); got.push(raw(&mut ws).await.replace(&hub.epoch, "epoch")); }
            hub.commit(line).await.unwrap();
            let k = if line["$"] == "TurnChanged" { "\"k\":\"turn\"" } else { "\"k\":\"entry\"" }; let subs = if i >= 3 { 2 } else { 1 };
            if let Some(a) = app.as_mut().filter(|_| !text.is_empty()) { a.shows(&[]).await }
            for _ in 0..subs * 2 { got.push(raw(&mut ws).await) } assert_eq!(got[got.len() - subs * 2..].iter().filter(|f| f.contains(k)).count(), subs, "{got:?}"); // its push and the thread's row
        }
        ws.send(Message::Text(json!({"id":3,"m":"unsubscribe","p":{"sub":1}}).to_string().into())).await.unwrap(); got.push(raw(&mut ws).await);
        if let Some(a) = &mut app { a.shows(&[]).await; }
        (got, app.map(|a| a.frames).unwrap_or_default())
    }
    let (before, _) = run("live-bytes-a", false).await; let (now, asked) = run("live-bytes-b", true).await;
    assert_eq!(before, now); assert!(!now.iter().any(|f| f.contains("paras")), "{now:?}");
    let entries = |fs: &mut dyn Iterator<Item = Value>| fs.filter(|v| v["k"] == "entry").map(|mut v| { v.as_object_mut().unwrap().shift_remove("paras"); v["sub"] = json!(1); v.to_string() }).collect::<Vec<_>>();
    let mut plain = entries(&mut now.iter().map(|f| serde_json::from_str(f).unwrap())); plain.dedup();
    assert_eq!(entries(&mut asked.into_iter()), plain);
}

/// The log has a message a moment before the model does (hub.rs, the commit). A socket woken between the two must not send the message and say its paragraphs still show.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_message_not_yet_in_the_model_never_stands_beside_its_paragraphs() {
    let (hub, port) = up("live-race").await; let mut a = App::sub(port).await;
    for round in 0..5 {
        let (first, text) = (format!("Round {round}."), format!("Round {round}.\n\nEnd"));
        hub.live_delta("t1", &text).await.unwrap(); a.shows(&[&first]).await; hub.live_end("t1").await.unwrap();
        let had = hub.store.len(); let model = hub.model.read().await;
        let (h, line) = (hub.hub.clone(), said(&format!("r{round}"), &text)); let done = tokio::spawn(async move { h.commit(&line).await.unwrap() });
        while hub.store.len() == had { tokio::time::sleep(Duration::from_millis(1)).await }
        assert!((model.lines as usize) == had && !hub.paras.shown("t1").is_empty(), "written, and not in the model");
        let _ = hub.changed.send(hub.store.len() as u64); a.quiet(150).await; assert_eq!((a.rows.len(), a.said.len()), (1, round), "neither gone nor twice while the model waits");
        drop(model); done.await.unwrap();
        let v = loop { let v = a.step().await; if v["k"] == "entry" { break v } }; assert_eq!(v["paras"], json!([])); assert!(a.rows.is_empty());
    }
}
/// The other way round: the model is ahead of a socket that has many lines to send. Each message takes its own paragraphs, no later one's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_socket_that_is_behind_keeps_a_row_until_it_sends_its_message() {
    let (hub, _port) = up("live-behind").await; let mut subs = Subs::default();
    for t in ["One.\n\nx", "Two.\n\nx"] { hub.live_delta("t1", t).await.unwrap(); hub.live_end("t1").await.unwrap(); }
    subs.next = 1; subs.subs.push((1, Topic::Thread("t1".into()))); let rows = super::super::live::begin(&hub, &mut subs.live, 1, "t1").await; assert_eq!(rows.as_array().unwrap().len(), 2);
    let start = hub.store.len(); let mut keys = vec![];
    for e in [said("b1", "One.\n\nx"), said("b2", "Two.\n\nx"), turn("idle")] { hub.commit(&e).await.unwrap(); }
    assert!(hub.paras.shown("t1").is_empty()); subs.live.grew(Some("t1")); assert!(subs.live.pushes(&hub).await.is_empty(), "nothing has gone yet for this socket");
    for at in start..hub.store.len() { let lines = hub.store.range(at, at + 1).unwrap(); let out = deltas(&hub, at, &lines, &mut subs).await; keys.extend(out.into_iter().filter(|v| v["k"] == "entry").map(|v| v["paras"].clone())); subs.live.seen = at + 1; assert!(subs.live.gone(&hub, at + 1).is_empty()); }
    assert_eq!(keys, [json!([rows[1]["id"]]), json!([])]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn opened_or_joined_again_mid_reply_it_starts_with_what_shows() {
    let (hub, port) = up("live-open").await; hub.live_delta("t1", "One.\n\nTwo.\n\nThr").await.unwrap();
    let mut a = App::sub(port).await; assert_eq!(a.rows.iter().map(|r| r.1.as_str()).collect::<Vec<_>>(), ["One.\n\nTwo."]);
    // `thread.open`, cold; then as a client that holds everything opens it: the `unchanged` answer has them too
    let mut b = App::new(port, "thread.open", json!({"thread":"t1"})).await; assert_eq!(b.rows, a.rows);
    let r = ask(&mut b.ws, 9, "thread.open", json!({"thread":"t1"})).await["result"].clone(); assert!(r.get("paras").is_none(), "only a request that asks: {r}");
    let mut have = r["h"].clone(); for e in r["entries"].as_array().unwrap() { have[s(e, "id")] = e["h"].clone(); }
    let c = App::new(port, "thread.open", json!({"thread":"t1","have":have,"epoch":r["epoch"],"sinceSeq":r["seq"]})).await; assert_eq!(c.rows, a.rows);
    let mut ws = open(port, "&enc=json").await; next(&mut ws).await; let u = ask(&mut ws, 1, "thread.open", json!({"thread":"t1","have":have,"epoch":r["epoch"],"sinceSeq":r["seq"],"paras":1})).await; assert_eq!((&u["result"]["unchanged"], u["result"]["paras"][0]["text"].as_str()), (&json!(true), Some("One.\n\nTwo.")), "{u}");
    hub.live_delta("t1", "ee.\n\nFour").await.unwrap(); for x in [&mut a, &mut b] { x.shows(&["One.\n\nTwo.\n\nThree."]).await; }
    // gone: no more of it
    assert_eq!(ask(&mut a.ws, 3, "unsubscribe", json!({"sub":a.sub})).await["ok"], true); hub.live_delta("t1", ".\n\nFive").await.unwrap(); b.until("Four", |b| b.rows[0].1.ends_with("Four.")).await; a.quiet(300).await;
    // and joined again after the message: the page has it, and no paragraph
    hub.live_end("t1").await.unwrap(); hub.commit(&said("m30", "One.\n\nTwo.\n\nThree.\n\nFour.\n\nFive")).await.unwrap();
    let d = App::new(port, "thread.open", json!({"thread":"t1"})).await; assert!(d.rows.is_empty()); assert!(d.said.last().unwrap().ends_with("Five"));
}

/// Text only as masked: a secret split over pieces, and one stored after its paragraph was sent, which the row's whole text then replaces.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn paragraphs_are_masked_and_sent_whole_when_the_mask_changes() {
    use crate::settings::mask;
    let _l = tokio::task::block_in_place(|| crate::settings::vault::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()));
    mask::clear_api(); mask::set_vault_values(vec!["LIVE-SECRET-0001".into()]);
    let (hub, port) = up("live-mask").await; let mut a = App::sub(port).await;
    for piece in ["Use LIVE-SE", "CRET-0001 and LATER-SEC", "RET-0002.\n\nNe"] { hub.live_delta("t1", piece).await.unwrap(); }
    let one = format!("Use {} and LATER-SECRET-0002.", "\u{2022}".repeat(16)); a.shows(&[&one]).await;
    mask::set_vault_values(vec!["LIVE-SECRET-0001".into(), "LATER-SECRET-0002".into()]);
    hub.live_delta("t1", "xt.\n\nEnd").await.unwrap(); let v = a.step().await; assert!(v.get("append").is_none() && v["text"].is_string(), "{v}");
    let two = format!("Use {} and {}.\n\nNext.", "\u{2022}".repeat(16), "\u{2022}".repeat(17)); assert_eq!(a.rows[0].1, two);
    assert!(!a.frames.iter().any(|f| f.to_string().contains("LIVE-SE")), "{:?}", a.frames); mask::set_vault_values(vec![]);
}

/// A lost connection: what was thrown away goes and the new attempt comes, in one push. Then the turn ends without a message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn text_thrown_away_leaves_with_the_push_that_brings_the_new() {
    let (hub, port) = up("live-drop").await; let mut a = App::sub(port).await; let mut plain = open(port, "&enc=json").await; next(&mut plain).await; ask(&mut plain, 1, "subscribe", json!({"topic":"thread","thread":"t1"})).await;
    hub.commit(&turn("running")).await.unwrap(); hub.live_delta("t1", "One.\n\nTw").await.unwrap(); a.shows(&["One."]).await; let old = a.rows[0].0.clone();
    hub.live_drop("t1").await.unwrap(); hub.live_delta("t1", "One.\n\nOther").await.unwrap();
    let v = a.step().await; assert_eq!((v["text"].as_str(), &v["ids"]), (Some("One."), &json!([v["id"]])), "{v}"); assert_ne!(v["id"], json!(old)); assert_eq!(a.rows.len(), 1);
    hub.live_drop("t1").await.unwrap(); a.shows(&[]).await; let v = a.frames.last().unwrap(); assert!(v["ids"] == json!([]) && v.get("id").is_none(), "{v}");
    hub.live_delta("t1", "Three.\n\nx").await.unwrap(); a.shows(&["Three."]).await; hub.commit(&turn("failed")).await.unwrap(); a.shows(&[]).await;
    while let Ok(Some(Ok(m))) = tokio::time::timeout(Duration::from_millis(200), plain.next()).await { assert!(!m.to_text().unwrap_or("").contains("paras")) }
}

/// At most one push for a thread in PACE, whatever the agent's pace, and the last of it is not lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_fast_reply_goes_at_a_steady_pace() {
    let (hub, port) = up("live-pace").await; let mut a = App::sub(port).await; let start = Instant::now();
    for i in 0..100 { hub.live_delta("t1", &format!("Paragraph {i}.\n\n")).await.unwrap(); tokio::time::sleep(Duration::from_millis(10)).await; }
    hub.live_delta("t1", "End").await.unwrap(); a.until("all of it", |a| a.rows.first().is_some_and(|r| r.1.ends_with("Paragraph 99."))).await;
    let most = start.elapsed().as_millis() / PACE.as_millis() + 2; assert!(a.at.len() as u128 <= most, "{} pushes, at most {most}", a.at.len()); assert!(a.at.len() >= 3);
    assert_eq!(a.rows[0].1, (0..100).map(|i| format!("Paragraph {i}.")).collect::<Vec<_>>().join("\n\n"));
}

/// A linked machine's thread shows nothing before its message, and a turn a bot has with itself neither.
#[tokio::test] async fn a_linked_thread_and_a_bots_own_turn_send_nothing() {
    use super::super::live::{begin, shown_in, Live};
    let more = r#"{"$":"ThreadCreated","id":"link~t9","project":"p1","title":"Far","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000050}
{"$":"MessagePosted","thread":"t2","msg":"n1","role":"system","text":"[Backplane] A job ended.","at":1700000052}
"#;
    let (h, _) = up_with("live-private", more).await; let mut live = Live::default();
    h.live_delta("link~t9", "Private.\n\nx").await.unwrap(); assert_eq!(begin(&h, &mut live, 1, "link~t9").await, json!([])); live.grew(None); assert!(live.pushes(&h).await.is_empty());
    h.live_delta("t2", "Private.\n\nx").await.unwrap(); assert!(shown_in(&h, "t2", true).await.is_empty(), "a bot's turn no person began"); assert_eq!(shown_in(&h, "t2", false).await.len(), 1, "any other thread's");
    h.live_end("t2").await.unwrap(); h.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"n2","role":"assistant","text":"Private.\n\nx","at":1700000053})).await.unwrap();
    h.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"n3","role":"user","text":"hello","at":1700000054})).await.unwrap(); h.live_delta("t2", "For you.\n\nx").await.unwrap();
    assert_eq!(shown_in(&h, "t2", true).await[0].1, "For you.");
}

/// What it costs on a phone's link, compressed as the apps ask (`z=deflate`): the frames of one reply for a client that asks and one that does not.
/// `BP_PARAS_COST=1 cargo test data_paragraph_cost -- --ignored --nocapture`: at an agent's pace (about 300 characters a second), 30 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] #[ignore = "a measurement"] async fn data_paragraph_cost() {
    // written prose, so it compresses as a reply does: paragraphs of a page of docs/
    let prose = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/voice.md")).unwrap(); let prose: Vec<String> = prose.split("\n\n").map(|p| p.replace('\n', " ")).filter(|p| (150..900).contains(&p.len()) && p.starts_with(char::is_alphabetic)).collect();
    async fn count(ws: &mut Ws, end: &tokio::sync::Notify) -> (usize, usize) { let (mut n, mut b) = (0, 0); loop { tokio::select! { m = ws.next() => { let d = m.unwrap().unwrap().into_data(); if d.len() > 2 { n += 1; b += d.len() } } _ = end.notified() => return (n, b) } } }
    let mut runs = vec![];
    for size in [900usize, 2_800, 6_000] { let prose = prose.clone(); runs.push(tokio::spawn(async move {
        let (hub, port) = up(&format!("live-cost-{size}")).await; let mut text = String::new();
        for p in prose { if text.len() < size { text.push_str(&p); text.push_str("\n\n") } } let text: String = text.chars().take(size).collect(); assert_eq!(text.chars().count(), size);
        let end = Arc::new(tokio::sync::Notify::new()); let mut jobs = vec![];
        for (z, asks) in [("&z=deflate", true), ("&z=deflate", false), ("", true), ("", false)] {
            let mut ws = open(port, &format!("&enc=json{z}")).await; let mut p = json!({"topic":"thread","thread":"t1"}); if asks { p["paras"] = json!(1) }
            ws.send(Message::Text(json!({"id":1,"m":"subscribe","p":p}).to_string().into())).await.unwrap(); for _ in 0..2 { ws.next().await.unwrap().unwrap(); }
            let end = end.clone(); jobs.push(tokio::spawn(async move { count(&mut ws, &end).await }));
        }
        let start = Instant::now(); let mut first = None; let chars: Vec<char> = text.chars().collect();
        for c in chars.chunks(6) { hub.live_delta("t1", &c.iter().collect::<String>()).await.unwrap(); if first.is_none() && !hub.paras.shown("t1").is_empty() { first = Some(start.elapsed()) } tokio::time::sleep(Duration::from_millis(19)).await; }
        hub.live_end("t1").await.unwrap(); let took = start.elapsed(); hub.commit(&said("m50", &text)).await.unwrap(); tokio::time::sleep(Duration::from_millis(500)).await; end.notify_waiters();
        let mut r = vec![]; for j in jobs { r.push(j.await.unwrap()) }
        println!("{} characters: first paragraph {:?} of {:?}; deflate asked {:?} not {:?} (+{} B); plain asked {:?} not {:?} (+{} B)", text.len(), first.unwrap_or(took), took, r[0], r[1], r[0].1 - r[1].1, r[2], r[3], r[2].1 - r[3].1);
    })) }
    for r in runs { r.await.unwrap() }
}
