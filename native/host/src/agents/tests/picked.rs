//! What a thread's instructions and tools are built on is chosen when its session starts and kept (agents/pick.rs).
use super::*;

const HARDWARE: &str = "# Goal\nA KiCad PCB with an RP2040.\n";
/// A Claude that keeps the instructions of each of its starts beside itself (`claude.p1`, `claude.p2`).
const KEEPS: &str = r#"#!/bin/sh
n=1; while [ -e "$0.p$n" ]; do n=$((n+1)); done
last=""; for a in "$@"; do [ "$last" = --append-system-prompt-file ] && cp "$a" "$0.p$n"; last="$a"; done
while IFS= read -r l; do
  case "$l" in
    *'"type":"user"'*) printf '%s\n' '{"type":"system","subtype":"init","session_id":"s-pick"}' \
        '{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"s-pick"}' ;;
  esac
done
"#;
fn eager(tools: &[Value]) -> Vec<&str> { tools.iter().filter(|t| t["_meta"]["anthropic/alwaysLoad"] == true).filter_map(|t| t["name"].as_str()).collect() }
/// `msg`: a message id of its own. Two hubs on one log that start within a second would give their first message the same one, and the second is then taken as sent already.
async fn turn(hub: &Arc<Hub>, th: &str, msg: &str) {
    let from = len(hub).await; assert_eq!(rpc(hub, "turn.start", json!({"thread":th,"text":"go on","msg":msg})).await["ok"], true);
    let ev = until(hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await; assert!(ev.iter().any(|e| turn_is(e, "completed")), "{ev:?}");
}
fn lines(ev: &[Value]) -> String { ev.iter().map(|e| format!("{e}\n")).collect() }
fn opus(log: String) -> String { log.replace("\"model\":\"\"", "\"model\":\"opus\"") }
fn put(d: &Path, rel: &str, body: &str) { let p = d.join(rel); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, body).unwrap(); }

/// Two processes of one session get the same instructions and the same schemas up front, whatever became of the folder between them.
async fn same_twice(name: &str, before: &[(&str, &str)], after: &[(&str, &str)]) -> (String, Vec<String>) {
    let sd = dir(&format!("{name}-bin")); script(&sd, "claude", KEEPS);
    let (hub, ag, home, work) = start(name, |w| { for (f, b) in before { put(w, f, b) } opus(base_log(w, 1, "")) }, |_| Cli::standin(&sd)).await;
    turn(&hub, T1, "m-one").await;
    let one: Vec<String> = eager(&ag.mcp.get().unwrap().list_tools(&ag, T1).await).into_iter().map(str::to_string).collect();
    let ev = log_from(&hub, 0).await; ag.shutdown();
    for (f, b) in after { put(&work, f, b) }
    let (hub, ag, home2, _w2) = start(&format!("{name}-2"), |_| lines(&ev), |_| Cli::standin(&sd)).await;
    turn(&hub, T1, "m-two").await;
    let two: Vec<String> = eager(&ag.mcp.get().unwrap().list_tools(&ag, T1).await).into_iter().map(str::to_string).collect(); ag.shutdown();
    let read = |n: &str, h: &Path| std::fs::read_to_string(sd.join(n)).unwrap().replace(&*h.to_string_lossy(), "HOME");
    let (a, b) = (read("claude.p1", &home), read("claude.p2", &home2));
    assert_eq!(a, b, "{name}: the second process begins with the same bytes"); assert_eq!(one, two, "{name}"); (a, one)
}

#[tokio::test(flavor = "multi_thread")] async fn a_plain_code_project_stays_lean_whatever_its_intent_file_says_later() {
    let code = [("Cargo.toml", "[package]"), ("src/main.rs", "fn main() {}")];
    for (n, before, after) in [("pick-code", [&code[..], &[(".backplane/intent.md", HARDWARE)]].concat(), vec![]), ("pick-code-later", code.to_vec(), vec![(".backplane/intent.md", HARDWARE)])] {
        let (p, tools) = same_twice(n, &before, &after).await;
        assert!(!p.contains("<cad>") && !p.contains("<kistack_skills") && p.contains("Never write a KiCad file"), "{n}: {p}");
        for t in ["kicad_edit", "viewer_render", "solidcraft_look"] { assert!(!tools.iter().any(|x| x == t), "{n}: {t} up front") }
    }
}
#[tokio::test(flavor = "multi_thread")] async fn a_hardware_project_with_only_its_intent_file_and_an_empty_one_keep_everything() {
    let code = [("Cargo.toml", "[package]"), ("src/main.rs", "fn main() {}")];
    for (n, before) in [("pick-intent", vec![(".backplane/intent.md", HARDWARE), ("notes.txt", "x")]), ("pick-empty", vec![])] {
        let (p, tools) = same_twice(n, &before, &code).await;
        assert!(p.contains("<cad>"), "{n}: {p}");
        for t in ["kicad_edit", "viewer_render"] { assert!(tools.iter().any(|x| x == t), "{n}: {t}") }
    }
}
/// A thread that names no model gets the text of the model its CLI runs, the same at its second start; where that is not known, and in a session from before, the long one.
#[tokio::test(flavor = "multi_thread")] async fn no_model_named_means_the_one_the_account_runs() {
    let sd = dir("pick-model-bin"); script(&sd, "claude", KEEPS);
    let inv = |label: &str| json!({"$":"SettingSet","key":"accounts.inventory","value":json!({"profiles":[{"id":"a1","provider":"claude","state":"connected","epoch":1,"catalog":[{"id":"default","label":label},{"id":"opus"}]}]}).to_string(),"at":1700000003});
    let bind = json!({"$":"SettingSet","key":format!("account.thread.{T1}.claude"),"value":json!({"id":"a1","epoch":1}).to_string(),"at":1700000003});
    let (hub, ag, _h, work) = start("pick-model", |w| { put(w, "Cargo.toml", "[package]"); base_log(w, 1, &lines(&[inv("Default (recommended) \u{b7} claude-opus-5-6"), bind])) }, |_| Cli::standin(&sd)).await;
    let cwd = work.to_string_lossy().into_owned(); let short = |p: &str| p.contains("<runtime>") && !p.contains("<backplane_user_input>");
    assert!(short(&ag.prompt_for(T1, &cwd).await), "the account's default is a frontier model");
    ag.pick_at_start(T1, &cwd, "", ("claude", ""), "a1", true).await;
    assert_eq!(ag.world().await.setting(&crate::agents::pick::key(T1)), "code|claude|claude-opus-5-6");
    let one = ag.prompt_for(T1, &cwd).await;
    // the account's default becomes another model, and the session goes on: the same bytes
    hub.commit(&inv("Default (recommended) \u{b7} claude-haiku-4-5")).await.unwrap(); hub.commit(&json!({"$":"SessionSet","id":T1,"session":"s1","at":1700000006})).await.unwrap();
    ag.pick_at_start(T1, &cwd, "s1", ("claude", ""), "a1", true).await; assert_eq!(ag.prompt_for(T1, &cwd).await, one);
    // a new session is chosen for anew; a session with nothing kept has the long text it began with
    hub.commit(&json!({"$":"SessionSet","id":T1,"session":"","at":1700000007})).await.unwrap(); ag.pick_at_start(T1, &cwd, "", ("claude", ""), "a1", true).await;
    assert!(!short(&ag.prompt_for(T1, &cwd).await));
    hub.commit(&inv("Default (recommended) \u{b7} claude-opus-5-6")).await.unwrap(); hub.commit(&json!({"$":"SettingSet","key":crate::agents::pick::key(T1),"value":"","at":1700000008})).await.unwrap();
    hub.commit(&json!({"$":"SessionSet","id":T1,"session":"s-old","at":1700000009})).await.unwrap(); assert!(!short(&ag.prompt_for(T1, &cwd).await));
    ag.shutdown();
}
/// A mail run starts without CAD text, CAD schemas and Backplane's plugins; a skill the message names is read from its file, and every tool stays listed.
#[tokio::test(flavor = "multi_thread")] async fn a_mail_run_starts_without_the_cad_texts() {
    let sd = dir("pick-mail-bin"); script(&sd, "claude", &KEEPS.replacen("last=\"\";", "printf '%s\\n' \"$@\" > \"$0.a$n\"; last=\"\";", 1).replacen("*'\"type\":\"user\"'*)", "*'\"type\":\"user\"'*) printf '%s\\n' \"$l\" > \"$0.l$n\";", 1));
    let run = "run1700-1";
    let (hub, ag, _h, work) = start("pick-mail", |w| { put(w, "notes.txt", "x"); put(w, ".backplane/intent.md", HARDWARE); let l = opus(base_log(w, 1, "")); let (head, th) = l.split_once('\n').unwrap(); format!("{head}\n{th}{}", th.replace(T1, run)) }, |_| Cli::standin(&sd)).await;
    let cwd = work.to_string_lossy().into_owned(); let mcp = ag.mcp.get().unwrap();
    assert!(ag.prompt_for(T1, &cwd).await.contains("<cad>"));
    let (own, mail) = (mcp.list_tools(&ag, T1).await, mcp.list_tools(&ag, run).await);
    assert!(eager(&own).contains(&"kicad_edit")); for t in ["kicad_edit", "viewer_render", "solidcraft_look"] { assert!(!eager(&mail).contains(&t), "{t}") }
    for t in &own { assert!(mail.iter().any(|m| m["name"] == t["name"]), "{} is not listed", t["name"]) }
    turn(&hub, run, "m-one").await; let p = std::fs::read_to_string(sd.join("claude.p1")).unwrap(); let args = std::fs::read_to_string(sd.join("claude.a1")).unwrap();
    assert!(!p.contains("<cad>") && !p.contains("<kistack_skills") && !p.contains("<available_skills>") && p.contains("Never write a KiCad file"), "{p}");
    assert!(!args.contains("--plugin-dir"), "{args}");
    ag.shutdown();
}
/// The thread's own words and real design files switch the CAD text on in a code project too, and every tool stays on its list.
#[tokio::test(flavor = "multi_thread")] async fn own_words_and_design_files_still_count_in_a_code_project() {
    let sd = dir("pick-own-bin"); script(&sd, "claude", KEEPS); let t2 = "t1700001001-1";
    let (hub, ag, _h, work) = start("pick-own", |w| { put(w, "Cargo.toml", "[package]"); put(w, ".backplane/intent.md", HARDWARE);
        opus(base_log(w, 2, &format!("{}\n", json!({"$":"MessagePosted","thread":T1,"msg":"m1","role":"user","text":"Design a KiCad PCB with an nRF54 and USB-C","at":1700000005})))) }, |_| Cli::standin(&sd)).await;
    let cwd = work.to_string_lossy().into_owned(); let mcp = ag.mcp.get().unwrap();
    assert!(ag.prompt_for(T1, &cwd).await.contains("<cad>")); assert!(!ag.prompt_for(t2, &cwd).await.contains("<cad>"));
    let (own, other) = (mcp.list_tools(&ag, T1).await, mcp.list_tools(&ag, t2).await);
    assert!(eager(&own).contains(&"kicad_edit")); assert!(!eager(&other).contains(&"kicad_edit"));
    let names = |v: &[Value]| v.iter().map(|t| t["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(names(&own), names(&other), "what may be asked for is the same");
    // a session from before the choice was kept goes on as it did
    hub.commit(&json!({"$":"SessionSet","id":t2,"session":"s-old","at":1700000006})).await.unwrap();
    assert!(ag.prompt_for(t2, &cwd).await.contains("<cad>"));
    ag.shutdown();
}
