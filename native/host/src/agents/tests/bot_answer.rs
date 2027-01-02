//! Whose a bot's answer is (#3950): a worker's report that joins the person's running turn leaves the answer visible; a turn the report starts is private.
//! Driven through the real actor and read as a phone reads it: pushed live, as one page, and with the page cut before every entry.
use super::*;

/// A codex that says "checking" and then works (a tool call is open with `tool`), until it is stopped or `$D/go` is there.
/// Each process has item ids of its own, as two turns within a second would otherwise share one. Started again with the report it answers; the report alone is a turn of its own.
const CODEX: &str = r#"#!/bin/bash
[ "$1" = --version ] && { echo "codex-cli 0.0.0"; exit 0; }
D=$(cd "$(dirname "$0")" && pwd); t=$(cat | tr '\n' ' '); case " $* " in *" --ephemeral "*) exit 0;; esac
printf '%s\n' "$t" >> "$D/prompts.log"; echo '{"type":"thread.started","thread_id":"cs-1"}'
say() { printf '{"type":"item.completed","item":{"id":"%s","type":"agent_message","text":"%s"}}\n' "$1" "$2"; }
trap 'exit 143' TERM
case "$t" in
  *zq-report*) n=$(wc -l < "$D/prompts.log" | tr -d ' '); say "r$n" "after the report"; [ -e "$D/long" ] && for i in $(seq 120); do echo "{\"type\":\"item.completed\",\"item\":{\"id\":\"c$n-$i\",\"type\":\"command_execution\",\"command\":\"step $i\"}}"; done; say "s$n" "answer $n";;
  *zq-question*) say "q$$" "checking"
    case "$t" in *tool*) echo '{"type":"item.started","item":{"id":"i2","type":"command_execution","command":"build"}}';; esac
    : > "$D/at-work"; while [ ! -e "$D/go" ]; do sleep 0.05; done
    case "$t" in *ends*) [ -e "$D/long" ] && for i in $(seq 200); do echo "{\"type\":\"item.completed\",\"item\":{\"id\":\"l$$-$i\",\"type\":\"command_execution\",\"command\":\"look $i\"}}"; done; say "e$$" "done without it";; *tool*) echo '{"type":"item.completed","item":{"id":"i2","type":"command_execution","command":"build"}}'; sleep 20 & wait $!;; esac;;
  *) say "h$$" "hello";;
esac
echo '{"type":"turn.completed","usage":{"input_tokens":100,"cached_input_tokens":40,"output_tokens":10}}'
"#;
const REPORT: &str = "[Backplane] Launched thread \"worker\" completed:\n\nzq-report";
struct B { hub: Arc<Hub>, ag: Arc<Agents>, sd: crate::plat::tmp::TempDir, th: String }
impl B {
    async fn new(name: &str, provider: &str, body: &str) -> B {
        let mut sd = dir(&format!("{name}-bin")); script(&sd, provider, body);
        // its own id: the tests' hubs share the process's record of which threads are bots'
        let th = format!("t1700000200-{name}"); crate::data::test_bot(&th);
        let log = |w: &Path| base_log(w, 2, "") + &format!("{}\n{}\n", json!({"$":"ThreadCreated","id":th,"project":"p1","title":"Bo","env":"local","branch":"","worktree":"","provider":provider,"model":"","at":1700000003}),
            json!({"$":"BotSet","id":"b1","name":"Bo","thread":th,"look":0,"persona":"","at":1700000004}));
        let (hub, ag, h, w) = start(name, log, |_| Cli::standin(&sd)).await; sd.keep(h); sd.keep(w); B { hub, ag, sd, th }
    }
    async fn ask(&self, text: &str) { assert_eq!(rpc(&self.hub, "turn.start", json!({"thread":self.th,"text":text})).await["ok"], true); }
    /// the question is asked, and the bot has posted its progress
    async fn at_work(&self, text: &str) { self.ask(text).await; wait_file(&self.sd.join("at-work")).await; self.said("checking").await; if text.contains("tool") { self.logged("the open call", |e| is(e, "ActivityLogged") && e["tone"] == "tool" && e.to_string().contains("build")).await } }
    async fn report(&self, n: u32) { self.ag.deliver_as("user", &self.th, &format!("t:{T2}:lr-{n}"), REPORT, Some((T2.into(), "launch".into(), String::new())), vec![]).await.unwrap() }
    async fn said(&self, text: &str) { self.logged(text, |e| is(e, "MessagePosted") && e["text"] == text).await }
    async fn logged(&self, what: &str, f: impl Fn(&Value) -> bool) { let ev = until(&self.hub, 0, 20, |ev| ev.iter().any(&f)).await; assert!(ev.iter().any(&f), "{what} never came: {ev:?}") }
    async fn ends(&self, n: usize) { let ev = until(&self.hub, 0, 20, |ev| ev.iter().filter(|e| turn_is(e, "completed")).count() >= n).await; assert!(ev.iter().filter(|e| turn_is(e, "completed")).count() >= n, "{ev:?}") }
    fn go(&self) { std::fs::write(self.sd.join("go"), "").unwrap() }
    /// What the person sees of the bot's words, the same by every way a client gets them.
    async fn shows(&self, want: &[&str]) {
        for (way, got) in crate::data::bot_said(&self.hub, &self.th).await { assert_eq!(got, want, "{way}: {:?}", log_from(&self.hub, 0).await.iter().filter(|e| is(e, "MessagePosted") || e["kind"] == "ride").collect::<Vec<_>>()) }
    }
}

#[tokio::test(flavor = "multi_thread")] async fn a_report_into_the_persons_turn_leaves_the_answer_visible() {
    let b = B::new("ba-steer", "codex", CODEX).await; b.at_work("zq-question").await; b.report(1).await; b.ends(1).await;
    b.shows(&["checking", "after the report", "answer 2"]).await;
    // the next report finds no turn: what it starts is the bot's own, and so is what joins that
    b.report(2).await; b.ends(2).await; b.shows(&["checking", "after the report", "answer 2"]).await; b.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_report_that_waited_for_a_tool_call_leaves_the_answer_visible() {
    let b = B::new("ba-tool", "codex", CODEX).await; b.at_work("zq-question tool").await; b.report(1).await; assert!(b.ag.mail_waits(&b.th), "it waits for the call"); b.go(); b.ends(1).await;
    b.shows(&["checking", "after the report", "answer 2"]).await; b.ag.shutdown();
}
/// The turn ends before the waiting report reached the agent: its own answer shows, the next turn is the report's.
#[tokio::test(flavor = "multi_thread")] async fn a_report_that_waited_past_the_turns_end_starts_a_private_one() {
    let b = B::new("ba-next", "codex", CODEX).await; b.at_work("zq-question tool ends").await; b.report(1).await; assert!(b.ag.mail_waits(&b.th)); b.go(); b.ends(2).await;
    b.shows(&["checking", "done without it"]).await; b.ag.shutdown();
}
/// The same with more said and done while it waited than the hub looks back for a message id.
#[tokio::test(flavor = "multi_thread")] async fn a_report_that_waited_long_starts_a_private_turn() {
    let b = B::new("ba-wait", "codex", CODEX).await; std::fs::write(b.sd.join("long"), "").unwrap(); b.at_work("zq-question tool ends").await; b.report(1).await; assert!(b.ag.mail_waits(&b.th)); b.go(); b.ends(2).await;
    b.shows(&["checking", "done without it"]).await; b.ag.shutdown();
}
/// What wakes a bot at rest writes no message. Mail or a room's post is the bot's own work; the person's answer to a card is theirs.
#[tokio::test(flavor = "multi_thread")] async fn a_wake_is_private_and_the_persons_answer_to_a_card_is_not() {
    let b = B::new("ba-wake", "codex", CODEX).await; b.ask("hi").await; b.ends(1).await; b.shows(&["hello"]).await;
    b.ag.wake_ride(&b.th, "triage:1", "zq-report by mail").await.unwrap(); b.ends(2).await; b.shows(&["hello"]).await;
    b.ag.ride_defer(&b.th, "answer-a1", "zq-report: the person chose B").await.unwrap(); b.ends(3).await; b.shows(&["hello", "after the report", "answer 3"]).await;
    b.ag.ride_defer(&b.th, "room:r1:2", "zq-report in the room").await.unwrap(); b.ends(4).await; b.shows(&["hello", "after the report", "answer 3"]).await; b.ag.shutdown();
}
/// Longer than any page: what began the turn is far above its last words.
#[tokio::test(flavor = "multi_thread")] async fn a_long_turn_is_whose_it_was_to_its_end() {
    let b = B::new("ba-long", "codex", CODEX).await; std::fs::write(b.sd.join("long"), "").unwrap(); b.at_work("zq-question").await; b.report(1).await; b.ends(1).await;
    b.shows(&["checking", "after the report", "answer 2"]).await; b.report(2).await; b.ends(2).await; b.shows(&["checking", "after the report", "answer 2"]).await; b.ag.shutdown();
}
/// The turn the account's limit cut starts again with a note of Backplane's: it is still the person's.
#[tokio::test(flavor = "multi_thread")] async fn a_turn_started_again_by_the_hub_stays_the_persons() {
    let b = B::new("ba-again", "codex", CODEX).await; b.at_work("zq-question").await; b.ag.interrupt(&b.th).await.unwrap(); until(&b.hub, 0, 10, |ev| ev.iter().any(|e| turn_is(e, "interrupted"))).await;
    b.ag.deliver(&b.th, "r1", crate::settings::driver::RESUME_TEXT, None, vec![]).await.unwrap(); b.ends(1).await; b.shows(&["checking", "hello"]).await; b.ag.shutdown();
}

/// Claude takes a line in place. `zq-question`: progress, then a step until `$D/go`. With `joins` the report is read in that step; else the question's own
/// command ends first, and Claude then begins the report as a command of its own.
const CLAUDE: &str = r#"#!/bin/sh
D=$(dirname "$0"); n=0
say() { printf '%s\n' "$1"; }
lc() { say "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$1\",\"state\":\"$2\"}"; }
words() { n=$((n + 1)); say "{\"type\":\"assistant\",\"message\":{\"id\":\"m$n\",\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"$1\"}]}}"; }
res() { say '{"type":"result","subtype":"success","is_error":false,"result":"done"}'; lc "$1" completed; }
while IFS= read -r l; do printf '%s\n' "$l" >> "$D/in.log"
  u=$(printf '%s' "$l" | sed -n 's/^{"uuid":"\([^"]*\)".*/\1/p'); lc "$u" queued
  case "$l" in
    *zq-question*) say '{"type":"system","subtype":"init","session_id":"rec-1","claude_code_version":"2.1.356"}'; lc "$u" started; f=$u; joins=; case "$l" in *joins*) joins=1;; esac; words checking; : > "$D/at-work";;
    *zq-report*) if [ -z "$f" ]; then lc "$u" started; words "on its own"; res "$u"; continue; fi
      while [ ! -e "$D/go" ]; do sleep 0.05; done
      if [ -n "$joins" ]; then lc "$u" started; lc "$u" completed; words "with the report"; res "$f"; else words "the answer"; res "$f"; lc "$u" started
        if [ -e "$D/stream" ]; then say '{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"one.\n\ntwo"}}}'; while [ ! -e "$D/on" ]; do sleep 0.05; done; fi
        words "on its own"; res "$u"; fi; f=;;
    *zq-card*) say '{"type":"system","subtype":"init","session_id":"rec-1","claude_code_version":"2.1.356"}'; lc "$u" started; words "as you chose"; res "$u";;
    *zq-room*) while [ ! -e "$D/go" ]; do sleep 0.05; done; words "the answer"; res "$f"; lc "$u" started; words "to the room"; res "$u"; f=;;
  esac
done
"#;
#[tokio::test(flavor = "multi_thread")] async fn claude_answers_the_person_and_the_report_apart() {
    for (name, words, want) in [("ba-cl-in", "zq-question joins", ["checking", "with the report"]), ("ba-cl-own", "zq-question", ["checking", "the answer"])] {
        let b = B::new(name, "claude", CLAUDE).await; b.at_work(words).await; b.report(1).await; b.go(); b.said(if words.contains("joins") { "with the report" } else { "on its own" }).await; b.ends(1).await;
        b.shows(&want).await; b.report(2).await; b.ends(2).await; b.shows(&want).await; b.ag.shutdown();
    }
}
/// Nor is a word of the report's command seen while Claude still writes it.
#[tokio::test(flavor = "multi_thread")] async fn claude_streams_nothing_of_a_private_command() {
    let b = B::new("ba-cl-live", "claude", CLAUDE).await; std::fs::write(b.sd.join("stream"), "").unwrap(); b.at_work("zq-question").await; b.report(1).await; b.go();
    let end = Instant::now() + Duration::from_secs(20);
    loop { let (seen, all) = crate::data::bot_streams(&b.hub, &b.th).await; assert_eq!(seen, 0); if all > 0 { break } assert!(Instant::now() < end, "nothing was streamed"); tokio::time::sleep(Duration::from_millis(5)).await }
    std::fs::write(b.sd.join("on"), "").unwrap(); b.ends(1).await; b.said("on its own").await; b.shows(&["checking", "the answer"]).await; b.ag.shutdown();
}
/// At rest, Claude begins with what waited: the person's answer to a card is theirs, and their post in a room is answered there.
#[tokio::test(flavor = "multi_thread")] async fn claude_answers_a_card_here_and_a_room_there() {
    let b = B::new("ba-cl-card", "claude", CLAUDE).await; b.ag.ride_defer(&b.th, "answer-a1", "zq-card: B").await.unwrap(); b.ends(1).await; b.shows(&["as you chose"]).await;
    b.at_work("zq-question").await; b.ag.deliver_as("user", &b.th, "room:r1:7", "[message from person in #ops] zq-room", Some(("person".into(), "room".into(), "r1".into())), vec![]).await.unwrap();
    b.go(); b.said("to the room").await; b.ends(2).await; b.shows(&["as you chose", "checking", "the answer"]).await; b.ag.shutdown();
}
/// A note that waited goes along with the person's question, under its command: the question is still the person's.
#[tokio::test(flavor = "multi_thread")] async fn claude_answers_a_question_a_note_went_along_with() {
    let b = B::new("ba-cl-note", "claude", CLAUDE).await; b.ag.ride_note(&b.th, "told:n1", "[Backplane] zq-note").await.unwrap(); b.at_work("zq-question joins").await;
    assert!(std::fs::read_to_string(b.sd.join("in.log")).unwrap().contains("zq-note"), "the note went along");
    b.report(1).await; b.go(); b.ends(1).await; b.shows(&["checking", "with the report"]).await; b.ag.shutdown();
}
