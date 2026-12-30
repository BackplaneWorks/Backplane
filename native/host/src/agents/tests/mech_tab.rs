//! `mech_tab` and `viewer_show` through the agents' own door: what the person asked for comes on screen, what an agent finished does not.
use super::*;
use crate::files::kicad::watch::viewer_report_from;
use crate::solidcraft::mechtab;

/// (a thread of its own: what a viewer reports is kept for the whole process, and other tests use T1)
const TH: &str = "t1700001001-1";
/// The `view` pushes a window got.
fn views(out: &mut crate::hub::Outbox) -> Vec<Value> { let mut v = vec![]; while let Ok(x) = out.try_recv() { if let crate::hub::Out::Value(x) = x { if x["t"] == "view" { v.push(x) } } } v }

#[tokio::test(flavor = "multi_thread")] async fn asked_comes_on_screen_and_unasked_leaves_the_view() {
    let bin = dir("mt-bin");
    let (hub, ag, _home, work) = start("mech-tab", |w| { std::fs::create_dir_all(w.join("mech")).unwrap(); for f in ["a", "b", "c"] { std::fs::write(w.join(format!("mech/{f}.step")), f).unwrap(); } base_log(w, 2, "") }, |_| Cli::standin(&bin)).await;
    mechtab::register(&ag);
    let abs = |f: &str| work.join(f).to_string_lossy().into_owned();
    let tab = |a: Value| { let ag = ag.clone(); async move { let t = ag.tool_sets().into_iter().find(|t| t.owns("mech_tab")).unwrap(); t.call(TH, "mech_tab", &a).await } };
    let mut out = hub.attach(7);
    viewer_report_from(7, TH, json!({"open": "mech", "part": "mech/a.step"})); let _ = views(&mut out);
    // the agent finished b: nothing is pushed, and it is told so
    let (ok, v) = ag.viewer_show(TH, &abs("mech/b.step"), "mech", true, true).await;
    assert!(ok && v["opened"] == false && v["on_screen"] == "mech/a.step" && v["shown"].is_null(), "{v}"); assert!(views(&mut out).is_empty());
    let (ok, v) = tab(json!({"action":"show","paths":["mech/b.step"]})).await;
    assert!(ok && v["person_sees"].as_str().unwrap().contains("mech/a.step is on screen, unchanged"), "{v}"); assert!(views(&mut out).is_empty());
    assert!(v["shown"].as_array().unwrap().iter().any(|x| x["path"] == "mech/b.step"), "{v}");
    // the same model again is told to the window: it draws the new geometry
    let (_, v) = ag.viewer_show(TH, &abs("mech/a.step"), "mech", false, true).await; assert_eq!(v["shown"], abs("mech/a.step")); assert_eq!(views(&mut out).len(), 1);
    // the person asked: it is pushed as theirs
    let (ok, v) = tab(json!({"action":"set","paths":[abs("mech/b.step"), "mech/c.step"],"asked":true})).await; assert!(ok, "{v}");
    let p = views(&mut out); assert_eq!((p.len(), &p[0]["path"], &p[0]["asked"]), (1, &json!(abs("mech/b.step")), &json!(true)), "{p:?}");
    assert_eq!((v["main"].as_str(), v["shown"].as_array().unwrap().len(), v["others"][0]["path"].as_str()), (Some("mech/b.step"), 2, Some("mech/a.step")), "{v}");
    // taken off while it is on show, as asked: the main one takes its place
    viewer_report_from(7, TH, json!({"open": "mech", "part": "mech/c.step"}));
    let (ok, v) = tab(json!({"action":"hide","paths":["mech/c.step"],"asked":true})).await; assert!(ok, "{v}"); assert_eq!(views(&mut out)[0]["path"], abs("mech/b.step"));
    // refusals change nothing
    let was = mechtab::read(&work.to_string_lossy());
    for a in [json!({"action":"show"}), json!({"action":"set","paths":[]}), json!({"action":"show","paths":["mech/none.step"]}), json!({"action":"show","paths":["mech/a.step","notes.md"]}), json!({"action":"x"})] { let (ok, v) = tab(a.clone()).await; assert!(!ok && v["error"].is_string(), "{a}: {v}") }
    assert_eq!(mechtab::read(&work.to_string_lossy()), was);
    // the person's own + and -, and a window's old list, which decides nothing anew
    let r = |p: Value| { let hub = hub.clone(); async move { mechtab::person(&hub, &p).await } };
    r(json!({"thread":TH,"op":"hide","path":"mech/b.step"})).await.unwrap(); assert_eq!(mechtab::read(&work.to_string_lossy()).unwrap().hide, ["mech/c.step", "mech/b.step"]);
    tab(json!({"action":"reset"})).await; r(json!({"thread":TH,"op":"show","path":"mech/a.step"})).await.unwrap();
    r(json!({"thread":TH,"op":"carry","map":{"mech/a.step":false,"mech/b.step":true,"mech/c.step":false,"../x.step":true}})).await.unwrap();
    let t = mechtab::read(&work.to_string_lossy()).unwrap(); assert_eq!((t.show, t.hide), (vec!["mech/a.step".to_string(), "mech/b.step".into()], vec!["mech/c.step".to_string()]));
    assert!(r(json!({"thread":TH,"op":"show","path":"../x.step"})).await.is_err());
}
