//! Rust statements of LAWS's turn, queue, ledger, background-work and usage laws that this module ported. Each test is named after its law
//! (scripts/law-map.tsv maps law -> `rust <test>`); the claim is the law's, stated over the Rust code.
use super::{bg, cmds::{Cmd, Cmds}, lines::Cx};
use serde_json::{json, Value};

fn lc(u: &str, st: &str) -> Value { json!({"type":"command_lifecycle","command_uuid":u,"state":st}) }
fn result() -> Value { json!({"type":"result","is_error":false,"result":"ok"}) }
fn failed() -> Value { json!({"type":"result","is_error":true,"subtype":"error_during_execution"}) }
fn one(u: &str, st: u8, wake: bool) -> Cmds { Cmds { cs: vec![Cmd { uuid: u.into(), st, err: false, text: String::new() }], mode: 1, wake } }
fn running_cx() -> Cx { let mut c = Cx::new("t1"); c.running = true; c }
/// Bg.demo: a thread with one background shell at work
fn demo() -> Cx { let mut c = Cx::new("t1"); c.bg = bg::lines("a\tx\tc1\tsleep 8\tshell"); c.bg_text = bg::show(&c.bg); c }
fn sys(c: &mut Cx, v: Value) { c.line(&v, 2); }

// ---- the command ledger ----
#[test] fn cmds_result_waits_lc() { assert_eq!(one("u1", 2, false).verdict(true, &result()), 1) }
#[test] fn cmds_lc_completed_ends() { assert_eq!(one("u1", 2, false).see(&result()).verdict(true, &lc("u1", "completed")), 3) }
#[test] fn cmds_tomb_error_quiet() { assert_eq!(one("u1", 2, false).stop(&[]).verdict(false, &failed()), 1) }
#[test] fn cmds_stop_then_new() { let c = one("u1", 2, false).stop(&[]).accept("u2").sent("u2").see(&failed()).see(&lc("u1", "cancelled")).see(&lc("u2", "started")).see(&result()); assert_eq!(c.verdict(true, &lc("u2", "completed")), 3) }
#[test] fn cmds_tomb_started_resumes() { assert_eq!(one("u1", 4, false).verdict(false, &lc("u1", "started")), 6) }

// ---- stuck turns ----

// ---- background work ----
#[test] fn bg_updated_ends_not_drops() {
    let mut c = demo(); sys(&mut c, json!({"type":"system","subtype":"task_updated","task_id":"a","patch":{"status":"completed"}}));
    assert_eq!(c.bg.len(), 1); assert!(bg::ended(&c.bg[0])); assert_eq!(bg::doing(&c.bg[0]), format!("{}completed", bg::ENDED)); assert_eq!(bg::field(&c.bg[0], 4), "shell")
}

// ---- Claude's lines ----
#[test] fn claude_result_running_completes() { let mut c = running_cx(); assert_eq!(c.line(&json!({"type":"result","is_error":false}), 9).events[0]["state"], "completed") }
#[test] fn claude_result_after_stop_interrupted() { let mut c = Cx::new("t1"); assert!(c.line(&json!({"type":"result","is_error":false}), 9).events.iter().all(|e| e["$"] != "TurnChanged")) }
// ---- usage and speed ----

// ---- small rules of hub / prompt ----
#[test] fn lost_text_not_carry_text() { for ls in [vec![], vec!["a\tx".to_string()]] { assert_ne!(bg::lost_text(&ls, "restart"), super::world::CARRY_TEXT) } }
