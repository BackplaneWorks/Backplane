use super::*;
use crate::{hub::{Cfg, Hub}, presenter::{Fut, Presenter}, settings::{mask, vault::TEST_LOCK}, wire};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::{sync::Arc, time::Duration};
use tokio_tungstenite::tungstenite::Message;

/// What shows when all of `text` but nothing more is written.
fn cut(text: &str) -> &str { Scan::default().more(text).last().map_or("", |c| text[..*c].trim_end_matches('\n')) }
fn nodes(s: &str) -> Vec<Value> { crate::md::nodes_json(&crate::md::render(s)) }

const REPLY: &str = "Intro line one\nand two.  \n\n# Head\n\nUnder the head, see [a link](https://example.com/a_b) and `code`.\n\n- item one\n  still one\n\n  its second paragraph\n- item two\n\n- item three\n\n1. first\n\n   ```sh\n   ls\n\n   pwd\n   ```\n\n2. second\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```rust\nfn x() {\n\n    y()\n}\n```\nStraight after the fence.\n\n~~~\ntilde\n\n~~~\n\n````md\n```js\n\ninner\n```\n\nmore\n````\n\n<details>\n<summary>S</summary>\n\nhidden\n\n</details>\n\n> quote\n> more\n\n---\n\nLast wörds 💥 here.\n\nThe end";

#[test] fn whatever_shows_draws_as_the_start_of_the_whole_reply_and_only_grows() {
    let whole = nodes(REPLY);
    let ends: Vec<usize> = REPLY.char_indices().map(|(i, c)| i + c.len_utf8()).collect();
    // every way to cut the pieces gives the same places
    for step in [1usize, 3, 7, 40, 5000] {
        let (mut s, mut at, mut raw, mut got) = (Scan::default(), 0, String::new(), vec![]);
        for e in ends.iter().copied().enumerate().filter(|(i, e)| i % step == step - 1 || *e == REPLY.len()).map(|x| x.1) { raw.push_str(&REPLY[at..e]); at = e; got.extend(s.more(&raw)); }
        assert!(got.windows(2).all(|w| w[0] < w[1]), "{got:?}"); assert!(got.len() >= 12, "{got:?}");
        assert_eq!(got, Scan::default().more(REPLY), "pieces of {step}");
        for c in &got {
            let shown = nodes(REPLY[..*c].trim_end_matches('\n'));
            assert_eq!(shown[..], whole[..shown.len()], "cut at {c}: {:?}", &REPLY[..*c]);
        }
    }
}
#[test] fn a_paragraph_is_finished_when_the_next_block_begins() {
    for (text, want) in [
        ("One.", ""), ("One.\n\n", ""), ("One.\n\nT", "One."), ("One.\nstill\n\nT", "One.\nstill"),
        ("One.\r\n\r\nTwo", "One.\r\n\r"),
        ("```\na\n\nb\n\nc", ""), ("```\na\n\nb\n```\n", ""), ("```\na\n\nb\n```\nT", "```\na\n\nb\n```"),
        ("~~~\na\n\nb", ""), ("````\n```\n\nb\n```\n\nc", ""),
        ("- a\n\n  b", ""), ("- a\n\n  b\n\n- c", "- a\n\n  b"), ("1. a\n\n   b", ""), ("- a\n\n    code\n\nT", "- a\n\n    code"),
        ("| a |\n|---|\n| 1 |", ""), ("| a |\n|---|\n| 1 |\n\nT", "| a |\n|---|\n| 1 |"),
        ("# H\n\nT", ""), ("One.\n\n# H\n\nT", "One."), ("# H\n\nT\n\nU", "# H\n\nT"),
        ("<details>\n\na\n\nb", ""), ("<div>\n<div>\n\n</div>\n\nx", ""), ("<div>\n\nx\n\n</div>\n\nT", "<div>\n\nx\n\n</div>"), ("<!-- a\n\nb", ""), ("<!-- a\n\n-->\n\nT", "<!-- a\n\n-->"),
        ("see [a\n\nT", "see [a"), // no link in the chat's Markdown runs over a blank line
        ("\n\nOne", ""),
    ] { assert_eq!(cut(text), want, "{text:?}"); }
}
/// Work for a long reply: the scan reads every byte about once, and a very long code block shows nothing till its end.
#[test] fn a_long_code_block_waits_for_its_end() {
    let p = Paras::new(true); let mut grew = p.grew.subscribe();
    p.delta("t", "Here it is:\n\n```\n");
    for i in 0..5000 { p.delta("t", &format!("line {i}\n\n")); }
    assert_eq!(p.shown("t")[0].1, "Here it is:"); assert!(grew.try_recv().is_ok()); assert!(grew.try_recv().is_err(), "one notice in 5,001 pieces");
    p.delta("t", "```\n\nDone"); assert!(p.shown("t")[0].1.ends_with("line 4999\n\n```"));
    p.delta("t", &"x".repeat(CAP)); p.delta("t", "\n\nmore\n\nmore"); assert!(p.shown("t")[0].1.ends_with("line 4999\n\n```"), "past the cap what shows stays");
}

/// The row goes out whole at every step: what a reply of 200 KB sends stays under 20 times its length, a short one shows each paragraph.
#[test] fn a_very_long_reply_does_not_cost_the_square_of_its_length() {
    let p = Paras::new(true); let (mut sent, mut steps, mut short, mut len) = (0, 0, 0, 0); let para = format!("{}.\n\n", "word ".repeat(60));
    while len + para.len() < 200_000 {
        let had = p.shown("t"); p.delta("t", &para); len += para.len(); let has = p.shown("t");
        if has != had { sent += has[0].1.len(); steps += 1; if len <= SMALL { short += 1 } }
    }
    assert_eq!(short, SMALL / para.len() - 1, "each paragraph of the first 8 KB (one waits for the next to begin)");
    assert!(sent < 20 * len && steps < 100, "{sent} bytes in {steps} steps for {len}");
    assert!(p.shown("t")[0].1.len() > len * 9 / 10);
}

fn with_secrets<T>(vals: &[&str], f: impl FnOnce() -> T) -> T {
    let _l = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    mask::clear_api(); mask::set_vault_values(vals.iter().map(|s| s.to_string()).collect()); let r = f(); mask::set_vault_values(vec![]); r
}
fn dots(n: usize) -> String { "\u{2022}".repeat(n) }
#[test] fn a_secret_split_over_pieces_is_masked_as_in_the_message() {
    with_secrets(&["SECRET-FIXTURE-1"], || {
        let whole = "Use SECRET-FIXTURE-1 now, é.\n\nNext";
        for at in 1..whole.len() {
            if !whole.is_char_boundary(at) { continue }
            let p = Paras::new(true); p.delta("t", &whole[..at]); p.delta("t", &whole[at..]);
            assert_eq!(p.shown("t")[0].1, format!("Use {} now, é.", dots(16)), "split at {at}");
            assert!(mask::mask(whole).starts_with(&p.shown("t")[0].1));
        }
        // one letter at a time, every state on the way
        let p = Paras::new(true);
        for c in whole.chars() { p.delta("t", &c.to_string()); assert!(!p.shown("t").iter().any(|(_, t)| t.contains("SECRET"))); }
    });
}
#[test] fn a_secret_over_a_paragraph_break_holds_the_paragraph_back() {
    with_secrets(&["-----KEY-----\nabc\n\ndef\n-----END-----"], || {
        let whole = "Before.\n\nThe key:\n-----KEY-----\nabc\n\ndef\n-----END-----\n\nAfter.\n\nLast";
        let p = Paras::new(true); let done = mask::mask(whole);
        for c in whole.chars() {
            p.delta("t", &c.to_string());
            for (_, t) in p.shown("t") { assert!(!t.contains("KEY") && !t.contains("abc"), "{t}"); assert!(done.starts_with(&t), "{t:?} is no start of {done:?}"); }
        }
        assert!(p.shown("t")[0].1.ends_with("After."));
        // the same words that turn out to be no secret show, a little later
        let p = Paras::new(true); p.delta("t", "-----KEY-----\nabc\n\nd"); assert!(p.shown("t").is_empty());
        p.delta("t", "ifferent"); assert_eq!(p.shown("t")[0].1, "-----KEY-----\nabc");
    });
}
#[test] fn a_secret_saved_after_its_paragraph_showed_is_masked_from_then_on() {
    let p = Paras::new(true); p.delta("t", "Use LATE-SECRET-22 now.\n\nNext");
    p.end("t");
    with_secrets(&["LATE-SECRET-22"], || {
        assert_eq!(p.shown("t")[0].1, format!("Use {} now.", dots(14)));
        p.committed(1, &[posted(&mask::mask("Use LATE-SECRET-22 now.\n\nNext"))]); assert!(p.shown("t").is_empty(), "and its message still takes its place");
    });
}

fn posted(text: &str) -> Value { json!({"$":"MessagePosted","thread":"t","msg":"m","role":"assistant","text":text}) }
#[test] fn paragraphs_stay_until_their_message_and_go_with_it() {
    let p = Paras::new(true);
    p.delta("t", "One.\n\nTwo"); p.end("t");
    assert_eq!(p.shown("t")[0].1, "One.", "the reply is written, its message not in the thread yet");
    // the next block begins before the first one's message is in: two rows, each with its own id
    p.delta("t", "Three.\n\nFour"); let two = p.shown("t"); assert_eq!(two.len(), 2); assert_ne!(two[0].0, two[1].0);
    p.committed(1, &[json!({"$":"MessagePosted","thread":"t","msg":"tell:1","role":"assistant","text":"Something else"}), json!({"$":"MessagePosted","thread":"u","role":"assistant","text":"One.\n\nTwo"})]);
    assert_eq!(p.shown("t").len(), 2, "another message takes nothing away");
    p.committed(1, &[posted("One.\n\nTwo"), json!({"$":"TurnChanged","thread":"t","state":"running"})]);
    assert_eq!(p.shown("t"), two[1..]);
    p.committed(1, &[json!({"$":"TurnChanged","thread":"t","state":"failed"})]); assert!(p.shown("t").is_empty(), "a turn that is over writes nothing");
    // a reply whose message never came goes with the next one's
    p.delta("t", "Lost.\n\nx"); p.end("t"); p.delta("t", "Kept.\n\nx"); p.end("t"); p.committed(1, &[posted("Kept.\n\nx")]); assert!(p.shown("t").is_empty());
    p.delta("t", "Half a line"); p.end("t"); assert!(p.held().is_empty(), "nothing shown, nothing kept");
}
#[test] fn a_reply_thrown_away_takes_only_its_own_paragraphs() {
    let p = Paras::new(true); let mut grew = p.grew.subscribe();
    p.dropped("t"); assert!(grew.try_recv().is_err(), "nothing written, nothing to tell");
    p.delta("t", "Done.\n\nend"); p.end("t"); p.delta("t", "One.\n\nTw"); while grew.try_recv().is_ok() {}
    p.dropped("t"); assert_eq!(p.shown("t").iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["Done."], "a finished block waits for its message");
    assert_eq!(grew.try_recv().ok().as_deref(), Some("t"), "the view is told"); p.dropped("t"); assert!(grew.try_recv().is_err());
    p.delta("t", "Other.\n\nTwo"); assert_eq!(p.shown("t")[1].1, "Other.", "the next attempt starts from nothing");
    p.committed(1, &[posted("Done.\n\nend"), posted("Other.\n\nTwo")]); p.end("t"); p.committed(1, &[posted("Other.\n\nTwo")]); assert!(p.shown("t").is_empty());
}
/// A socket that has sent the log only as far as some line keeps the rows later lines took, and no others.
#[test] fn a_row_leaves_with_the_line_that_took_it() {
    let p = Paras::new(true); let left = |rows: &[(String, String)], upto| { let mut r = rows.to_vec(); p.left(&mut r, upto); r };
    p.delta("t", "One.\n\nx"); p.end("t"); p.delta("t", "Two.\n\nx"); p.end("t"); p.delta("t", "Three.\n\nx"); let all = p.shown("t"); assert_eq!(all.len(), 3);
    p.committed(10, &[json!({"$":"ActivityLogged","thread":"t"}), posted("One.\n\nx"), posted("Two.\n\nx")]);
    assert_eq!((left(&all, 10), left(&all, 11), left(&all, 12)), (all.clone(), all[1..].to_vec(), all[2..].to_vec()));
    p.committed(13, &[json!({"$":"TurnChanged","thread":"t","state":"idle"})]);
    assert_eq!((left(&all, 12), left(&all, 13)), (all[2..].to_vec(), vec![]));
    p.delta("t", "Thrown.\n\nx"); let row = p.shown("t"); assert_eq!(left(&row, 0), row); p.dropped("t"); assert!(left(&row, 0).is_empty(), "thrown away: no line will take it");
}
#[test] fn off_a_linked_machine_and_an_api_error_show_nothing() {
    let p = Paras::new(false); p.delta("t", "One.\n\nTwo"); assert!(p.shown("t").is_empty()); p.watch(1, Some("t")); assert!(!p.watched_by(1, "t"));
    let p = Paras::new(true); p.delta("link~t", "One.\n\nTwo"); assert!(p.shown("link~t").is_empty());
    p.delta("t", "API Error: 500 x\n\nTwo\n\nThree"); assert!(p.shown("t").is_empty());
}

// ---- over the hub's view socket ----------------------------------------------------------------------------------
/// Answers every view with the paragraphs it was given.
struct Echo;
impl Presenter for Echo {
    fn name(&self) -> &'static str { "echo" }
    fn wants_log(&self) -> bool { false }
    fn fold<'a>(&'a self, _: &'a Value) -> Fut<'a, ()> { Box::pin(async { Ok(()) }) }
    fn view<'a>(&'a self, p: &'a Value) -> Fut<'a, Value> { let v = p["liveParas"].clone(); Box::pin(async move { Ok(json!({"remoteReady":true,"shown":{"paras":v},"session":{},"cmds":[]})) }) }
}
type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
struct Desk { ws: Ws, greeting: Value, view: String, id: u64, asks: bool, shown: Value, notices: usize }
impl Desk {
    async fn open(port: u16, thread: &str, asks: bool) -> Desk {
        let ws = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws?view=1&mobile=1&enc=cbor&token=tok")).await.unwrap().0;
        let mut d = Desk { ws, greeting: Value::Null, view: String::new(), id: 1 << 47, asks, shown: Value::Null, notices: 0 };
        d.greeting = d.frame(3000).await.unwrap(); d.ask("view.open", thread).await; d
    }
    async fn frame(&mut self, ms: u64) -> Option<Value> {
        loop { match tokio::time::timeout(Duration::from_millis(ms), self.ws.next()).await { Err(_) => return None, Ok(Some(Ok(Message::Binary(b)))) => return crate::cbor::decode(&b).ok(), Ok(Some(Ok(_))) => {} x => panic!("{x:?}") } }
    }
    async fn ask(&mut self, m: &str, thread: &str) { self.see(m, "thread", thread).await; }
    /// The answer's revision.
    async fn see(&mut self, m: &str, kind: &str, thread: &str) -> u64 {
        self.id += 1;
        let mut p = json!({"version":1,"hub":"h","generation":self.greeting["generation"],"epoch":self.greeting["epoch"],"requestRevision":self.id - (1 << 47),"viewId":self.view,"target":{"kind":kind,"id":thread},"session":{"sel":thread}});
        if self.asks { p["paragraphs"] = json!(1) }
        self.ws.send(Message::Binary(crate::cbor::encode(&json!({"id":self.id,"m":m,"p":p})).into())).await.unwrap();
        loop { let f = self.frame(5000).await.expect("a reply"); if f["t"] == "reply" && f["id"] == self.id { assert_eq!(f["ok"], true, "{f}"); self.view = f["result"]["viewId"].as_str().unwrap().into(); self.shown = f["result"]["shown"]["paras"].clone(); let r = &f["result"]["viewRevision"]; return r.as_u64().or(r.as_str().and_then(|r| r.parse().ok())).expect("a revision") } }
    }
    /// As the desktop: asks again on every notice, until none comes for a while.
    async fn follow(&mut self, thread: &str) { while let Some(f) = self.frame(400).await { if f["t"] == "view.changed" { self.notices += 1; self.ask("view.update", thread).await } } }
    fn text(&self) -> &str { self.shown[0]["text"].as_str().unwrap_or("") }
}
const LOG: &str = "{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"P\",\"root\":\"/x\",\"at\":1}\n{\"$\":\"ThreadCreated\",\"id\":\"t\",\"project\":\"p1\",\"title\":\"T\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1}\n{\"$\":\"ThreadCreated\",\"id\":\"u\",\"project\":\"p1\",\"title\":\"U\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1}\n{\"$\":\"MessagePosted\",\"thread\":\"t\",\"msg\":\"q\",\"role\":\"user\",\"text\":\"hi\",\"at\":2}\n{\"$\":\"MessagePosted\",\"thread\":\"u\",\"msg\":\"q2\",\"role\":\"user\",\"text\":\"hi\",\"at\":2}\n";
async fn up(name: &str) -> (crate::hub::TestHub, u16) {
    let dir = crate::plat::tmp::dir(name);
    std::fs::write(dir.join("token"), "tok").unwrap(); std::fs::write(dir.join("events.jsonl"), LOG).unwrap();
    let hub = Hub::start(Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Echo)).await.unwrap();
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let port = l.local_addr().unwrap().port();
    { let hub = hub.clone(); tokio::spawn(async move { loop { let (s, _) = l.accept().await.unwrap(); let h = hub.clone(); tokio::spawn(async move { let _ = wire::serve(h, s).await; }); } }); }
    (crate::hub::TestHub { hub, _tmp: dir }, port)
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_view_that_asks_is_told_of_each_paragraph_and_no_other_view_hears_of_it() {
    let (hub, port) = up("paras-view").await; let n = hub.store.len();
    let (mut new, mut old, mut other) = (Desk::open(port, "t", true).await, Desk::open(port, "t", false).await, Desk::open(port, "u", true).await);
    // settle what the start itself changed
    tokio::join!(new.follow("t"), old.follow("t"), other.follow("u")); (new.notices, old.notices, other.notices) = (0, 0, 0);
    let n = hub.store.len().max(n);
    for i in 0..5 {
        for _ in 0..40 { hub.live_delta("t", &format!("w{i} ")).await.unwrap(); }
        hub.live_delta("t", "end.\n\nN").await.unwrap();
        tokio::join!(new.follow("t"), old.follow("t"), other.follow("u"));
        assert_eq!(new.text().matches("end.").count(), i + 1); assert!(!new.text().ends_with('N'), "no half-written text");
    }
    assert_eq!((new.notices, old.notices, other.notices), (5, 0, 0), "205 pieces, 5 paragraphs");
    assert_eq!(hub.store.len(), n, "nothing in the log");
    // a client that joins (or comes back) in the middle has them at once
    let late = Desk::open(port, "t", true).await; assert_eq!(late.text(), new.text());
    // the reply is whole and its message is in: the paragraphs are gone from the picture that has it
    hub.live_end("t").await.unwrap(); new.ask("view.update", "t").await; assert_eq!(new.text().matches("end.").count(), 5);
    let text = hub.paras.shown("t")[0].1.clone() + "\n\nN";
    hub.commit(&json!({"$":"MessagePosted","thread":"t","msg":"m1","role":"assistant","text":text,"at":3})).await.unwrap();
    new.follow("t").await; assert!(new.shown.is_null(), "{}", new.shown);
}
/// A stop, a failed turn and a hub that starts again leave none behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_ends_them_with_the_message_it_posts() {
    let (hub, port) = up("paras-stop").await; let mut d = Desk::open(port, "t", true).await;
    hub.live_delta("t", "One.\n\nTwo is not wri").await.unwrap(); d.follow("t").await; assert_eq!(d.text(), "One.");
    hub.live_end("t").await.unwrap();
    hub.commit_many(&[json!({"$":"MessagePosted","thread":"t","msg":"live:t:1:stopped","role":"assistant","text":"One.\n\nTwo is not wri","at":3}), json!({"$":"TurnChanged","thread":"t","state":"interrupted","at":3})]).await.unwrap();
    d.follow("t").await; assert!(d.shown.is_null()); assert!(hub.paras.held().is_empty());
}
/// Many bots woken in a row give a window that shows a room few words (wire/gather.rs), and the last picture has all of it. A thread's news come as ever.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_room_hears_little_of_the_waking_and_all_of_it_in_the_end() {
    let (hub, port) = up("gather").await;
    hub.commit(&json!({"$":"RoomSet","id":"r","name":"R","members":"","ephemeral":false,"closed":false,"at":3})).await.unwrap();
    let mut d = Desk::open(port, "t", false).await; d.see("view.open", "room", "r").await;
    while let Some(f) = d.frame(400).await { if f["t"] == "view.changed" { d.see("view.update", "room", "r").await; } } // what the start itself changed
    let waking = hub.news.underway(); let (h, start) = (hub.hub.clone(), std::time::Instant::now());
    let logged = tokio::spawn(async move {
        for i in 0..150 { h.commit(&json!({"$":"BotWoke","bot":format!("b{i}"),"hop":0,"at":4})).await.unwrap(); tokio::time::sleep(Duration::from_millis(10)).await; }
        drop(waking); h.revision().await
    });
    let (mut words, mut seen, mut took) = (0u32, 0, Duration::ZERO);
    while let Some(f) = d.frame(2000).await { if f["t"] == "view.changed" { words += 1; took = start.elapsed(); seen = d.see("view.update", "room", "r").await; } }
    let last = logged.await.unwrap();
    assert!(seen >= last, "the window's last picture is of {seen}, the waking ended at {last}");
    // measured against the time to the last word, so a slow computer may take as long as it likes; one more for the last, which may come 50 ms after all are awake
    let most = (took.as_millis() / wire::gather::GATHER.as_millis()) as u32 + 1; assert!(words >= 1 && words <= most, "{words} words in {took:?}, at most {most}");
}
