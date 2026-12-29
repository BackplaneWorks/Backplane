//! `viewer_show` with nobody there: a hub with no connection and no linked machine answers at once, in the words it had after waiting 3 s.
//! Any connection, also one that has not said what it shows, and any linked machine is waited for as before.
use super::*;
use crate::files::kicad::watch::viewer_report_from;

/// One linked machine of the owner's; its windows' reports come in through `/far/rpc`, not over a connection of this hub's.
struct Linked;
impl crate::api::FarRouter for Linked {
    fn wants(&self, _: &str, _: &Value) -> bool { false }
    fn call<'a>(&'a self, _: &'a Arc<Hub>, _: u64, _: &'a Value, _: &'a str, _: &'a Value) -> crate::api::Fut<'a, Vec<Value>> { Box::pin(async { vec![] }) }
    fn machines(&self) -> Vec<(String, String, String)> { vec![("l1".into(), "other".into(), String::new())] }
}

#[tokio::test(flavor = "multi_thread")] async fn a_show_nobody_can_see_is_answered_at_once_and_a_window_still_opening_is_waited_for() {
    let bin = dir("va-bin");
    let (hub, ag, _home, work) = start("viewer-alone", |w| { std::fs::write(w.join("b.kicad_pcb"), "(kicad_pcb)").unwrap(); std::fs::write(w.join("b.kicad_pro"), "{}").unwrap(); base_log(w, 1, "") }, |_| Cli::standin(&bin)).await;
    let b = work.join("b.kicad_pcb").to_string_lossy().into_owned();
    let show = || { let (ag, b) = (ag.clone(), b.clone()); async move { let t = std::time::Instant::now(); let (ok, v) = ag.viewer_show(T1, &b, "board", true, true).await; assert!(ok, "{v}"); (v, t.elapsed()) } };
    // a connection that says nothing: the whole wait (60 looks 50 ms apart), and the answer both cases share
    let out = hub.attach(7);
    let (waited, t) = show().await; assert!(t >= Duration::from_millis(3000), "{t:?}");
    assert_eq!((&waited["shown"], &waited["settled"]), (&json!(b), &json!(false)), "{waited}");
    // nobody: not one look's pause
    drop(out); hub.detach(7); assert!(hub.clients().is_empty());
    let (alone, t) = show().await; assert_eq!(alone, waited, "the same words"); assert!(t < Duration::from_millis(1500), "{t:?}");
    // a window that has only just connected, and says what it shows a moment later, is found
    let _out = hub.attach(8);
    let late = tokio::spawn({ let b = b.clone(); async move { tokio::time::sleep(Duration::from_millis(700)).await; viewer_report_from(8, T1, json!({"open": "board", "key": format!("0||{b}")})) } });
    let (v, t) = show().await; late.await.unwrap(); assert_eq!(v["settled"], true, "{v}"); assert!(t >= Duration::from_millis(600), "{t:?}");
    // one that got the push and lost its connection for a moment is waited for too
    let gone = tokio::spawn({ let (hub, b) = (hub.clone(), b.clone()); async move { tokio::time::sleep(Duration::from_millis(200)).await; hub.detach(8); tokio::time::sleep(Duration::from_millis(500)).await; let o = hub.attach(9); viewer_report_from(9, T1, json!({"open": "board", "key": format!("0||{b}")})); o } });
    let (v, _) = show().await; let _o = gone.await.unwrap(); assert_eq!(v["settled"], true, "{v}");
    // no connection here, but a linked machine: its window's report is waited for and found
    drop(_o); hub.detach(9); assert!(hub.clients().is_empty()); hub.set_far_router(Arc::new(Linked));
    let far = tokio::spawn({ let b = b.clone(); async move { tokio::time::sleep(Duration::from_millis(700)).await; viewer_report_from(hub.fresh_client(), T1, json!({"open": "board", "key": format!("0||{b}"), "page": "from the link"})) } });
    let (v, t) = show().await; far.await.unwrap(); assert_eq!((&v["settled"], &v["viewer"]["page"]), (&json!(true), &json!("from the link")), "{v}"); assert!(t >= Duration::from_millis(600), "{t:?}");
}
