use super::*;
#[test]
fn r170_three_names_for_thirty_writers() {
    use crate::files::others::{Writer,names};
    let all: Vec<_> = (1..=30).map(|n| Writer{id:n.to_string(),title:format!("Fixture {n}")}).collect();
    assert_eq!(names(&all), "'Fixture 1', 'Fixture 2', 'Fixture 3' and 27 more");
}

#[tokio::test]
async fn r170_restore_card_names_the_command_after_closing() {
    use crate::agents::snapguard::{RESTORE_TOOL,RESTORE_YES};
    let bin = dir("card-bin");
    let (hub, ag, _home, work) = start("card", |w| base_log(w,2,""), |_| Cli::standin(&bin)).await;
    std::fs::write(work.join("notes"),"first").unwrap();
    let g = ag.take_snapshot(T1,&work.to_string_lossy()).await.unwrap();
    std::fs::write(work.join("notes"),"draft").unwrap();
    running(&hub).await;
    hub.commit(&json!({"$":"SettingSet","key":"restore.ask.q170","value":format!("{}\n{}",g.top,g.turn),"at":now_s()})).await.unwrap();
    hub.commit(&json!({"$":"AskOpened","id":"q170","thread":T1,"kind":"input","tool":RESTORE_TOOL,"detail":"Restore?","options":RESTORE_YES,"at":now_s()})).await.unwrap();
    let r = rpc(&hub,"ask.answer",json!({"id":"q170","answer":RESTORE_YES})).await;
    assert!(r["ok"]==false && r.to_string().contains("/restore 1"),"{r}");
    assert!(!ag.world().await.asks.contains_key("q170"));
    assert_eq!(std::fs::read_to_string(work.join("notes")).unwrap(),"draft");
    let r = rpc(&hub,"turn.start",json!({"thread":T1,"text":"/restore 1"})).await;
    assert_eq!(r["ok"],true,"{r}");
    assert_eq!(std::fs::read_to_string(work.join("notes")).unwrap(),"first");
    ag.shutdown();
}

const OTHER: &str = "t1700001001-1";
async fn running(hub: &Hub) {
    hub.commit(&json!({"$":"TurnChanged","thread":OTHER,"state":"running","at":now_s()})).await.unwrap();
}

#[tokio::test(flavor="multi_thread",worker_threads=2)]
async fn r170_restore_checks_the_other_writer_before_touching_a_file() {
    let bin = dir("sibling-bin");
    script(&bin, "claude", RECORDS);
    let (hub, ag, _home, work) = start("sibling", |w| base_log(w,2,""), |_| Cli::standin(&bin)).await;
    crate::files::register_for_test(&hub);
    let root = work.to_string_lossy();
    std::fs::write(work.join("notes"), "first").unwrap();
    ag.take_snapshot(T1, &root).await.unwrap();
    crate::files::git::checkpoint_capture(&root,T1,0).await.unwrap();
    running(&hub).await;
    std::fs::write(work.join("notes"), "draft").unwrap();
    for (method,p) in [("git.revert",json!({"thread":T1,"turn":0})), ("thread.restore",json!({"thread":T1,"turn":1}))] {
        let r = rpc(&hub,method,p.clone()).await;
        assert!(r["ok"]==false && r.to_string().contains("Fixture 1"), "{r}");
        let auto = Caller { gen:"internal".into(), client:0 };
        let r = hub.rpc_for(method).unwrap().call(&hub,&auto,&json!(9),method,&p).await;
        assert_eq!(r[0]["ok"],false,"{r:?}");
        assert_eq!(std::fs::read_to_string(work.join("notes")).unwrap(),"draft");
        let from = len(&hub).await;
        let r = rpc(&hub,method,p).await;
        assert_eq!(r["ok"],true,"{r}");
        assert_eq!(std::fs::read_to_string(work.join("notes")).unwrap(),"first");
        let told = |events: &[Value]| events.iter().any(|e| e["thread"]==OTHER && e["summary"].as_str().is_some_and(|s| s.contains("Fixture 0")));
        assert!(told(&until(&hub,from,5,told).await));
        std::fs::write(work.join("notes"),"draft").unwrap();
    }
    ag.shutdown();
}

#[tokio::test]
async fn r170_only_the_same_checkout_and_the_same_people_can_confirm() {
    use crate::files::others::{active,before,Back};
    let bin = dir("separate-bin");
    let (hub, ag, _home, work) = start("separate", |w| base_log(w,2,""), |_| Cli::standin(&bin)).await;
    let root = work.to_string_lossy();
    ag.take_snapshot(T1, &root).await.unwrap();
    let sub = work.join("sub");
    std::fs::create_dir(&sub).unwrap();
    let wt = bin.join("separate");
    assert!(std::process::Command::new("git").current_dir(&work).args(["worktree","add","--detach"]).arg(&wt)
        .arg(crate::files::snapshot::snap_ref(T1,1)).status().unwrap().success());
    let link = |dir: &Path| json!({"$":"WorktreeSet","id":OTHER,"branch":"","worktree":dir.to_string_lossy(),"at":now_s()});
    hub.commit(&link(&wt)).await.unwrap();
    running(&hub).await;
    assert!(active(&hub,T1,&root).await.is_empty());
    hub.commit(&link(&sub)).await.unwrap();
    assert!(before(&hub,T1,&root,Back::Restore(2),true).await.is_err());
    assert!(before(&hub,T1,&root,Back::Restore(3),true).await.is_err());
    assert!(before(&hub,T1,&root,Back::Revert(3),true).await.is_err());
    hub.commit(&json!({"$":"ThreadRenamed","id":OTHER,"title":"Different","at":now_s()})).await.unwrap();
    assert!(before(&hub,T1,&root,Back::Revert(3),true).await.unwrap_err().contains("Different"));
    assert!(before(&hub,T1,&root,Back::Revert(3),true).await.is_ok());
    assert!(before(&hub,T1,&root,Back::Revert(3),true).await.is_err());
    ag.shutdown();
}

#[tokio::test]
async fn r170_commit_reports_unfinished_work() {
    let bin = dir("commit-bin");
    let (hub, ag, _home, work) = start("mention", |w| base_log(w,2,""), |_| Cli::standin(&bin)).await;
    crate::files::register_for_test(&hub);
    ag.take_snapshot(T1,&work.to_string_lossy()).await.unwrap();
    // the person's name is this repository's own: a build box has none
    for (k,v) in [("user.name","t"),("user.email","t@t")] { assert!(std::process::Command::new("git").current_dir(&work).args(["config",k,v]).status().unwrap().success()); }
    running(&hub).await;
    std::fs::write(work.join("notes"), "draft").unwrap();
    let from = len(&hub).await;
    let r = rpc(&hub,"git.act",json!({"thread":T1,"action":"commit","message":"notes"})).await;
    assert_eq!(r["ok"],true,"{r}");
    assert!(log_from(&hub,from).await.iter().any(|e| e["summary"].as_str().is_some_and(|s| s.contains("Fixture 1"))));
    ag.shutdown();
}

#[tokio::test]
async fn r170_design_names_a_finished_sibling_but_keeps_one_owner() {
    let bin = dir("design-bin");
    let (hub, ag, _home, work) = start("design-sibling", |w| base_log(w,2,""), |_| Cli::standin(&bin)).await;
    let root = work.to_string_lossy();
    ag.take_snapshot(T1,&root).await.unwrap();
    running(&hub).await;
    hub.commit(&json!({"$":"TurnChanged","thread":OTHER,"state":"completed","at":now_s()})).await.unwrap();
    let body = crate::agents::design::design_body(T1,"Fixture 0","turn","");
    let shown = crate::files::others::design(&hub,T1,&root,"turn",body).await;
    assert!(shown.contains("Fixture 1") && shown.matches("Backplane-Thread:").count()==1,"{shown}");
    ag.shutdown();
}

#[tokio::test]
async fn r170_current_writers_on_the_turn_only() {
    let bin = dir("context-bin");
    let (hub, ag, _home, _work) = start("context", |w| base_log(w,2,""), |_| Cli::standin(&bin)).await;
    ag.take_snapshot(T1,&_work.to_string_lossy()).await.unwrap();
    let alone = ag.recall_turn(T1,"hello").await;
    running(&hub).await;
    let together = ag.recall_turn(T1,"hello").await;
    assert!(together.contains("Fixture 1") && together.contains("do not overwrite"), "{together}");
    hub.commit(&json!({"$":"TurnChanged","thread":OTHER,"state":"completed","at":now_s()})).await.unwrap();
    assert_eq!(ag.recall_turn(T1,"hello").await,alone);
    ag.shutdown();
}

/// The other thread hears the command that brings its work back only when the Revert kept something, and that command asks about the other thread too.
#[tokio::test(flavor="multi_thread",worker_threads=2)]
async fn a_revert_tells_the_others_how_it_comes_back_and_the_way_back_asks_too() {
    let bin = dir("sibling-kept-bin");
    script(&bin, "claude", RECORDS);
    let (hub, ag, _home, work) = start("sibling-kept", |w| base_log(w,2,""), |_| Cli::standin(&bin)).await;
    crate::files::register_for_test(&hub);
    let root = work.to_string_lossy();
    let notes = || std::fs::read_to_string(work.join("notes")).unwrap();
    std::fs::write(work.join("notes"), "first").unwrap();
    ag.take_snapshot(T1, &root).await.unwrap(); // (the folder is a repository now, with this state committed)
    crate::files::git::checkpoint_capture(&root,T1,0).await.unwrap();
    running(&hub).await;
    let heard = async |from: usize| {
        let of = |ev: &[Value]| ev.iter().find(|e| e["thread"]==OTHER && e["summary"].as_str().is_some_and(|s| s.contains("put the project back"))).map(|e| e["summary"].as_str().unwrap().to_string());
        of(&until(&hub,from,5,|ev| of(ev).is_some()).await).expect("the other thread is told")
    };
    let revert = async || { let p = json!({"thread":T1,"turn":0}); assert_eq!(rpc(&hub,"git.revert",p.clone()).await["ok"],false); let from = len(&hub).await; let r = rpc(&hub,"git.revert",p).await; assert_eq!(r["ok"],true,"{r}"); from };
    // nothing to bring back: no command
    let said = heard(revert().await).await;
    assert!(said.contains("to the end of turn 0.") && !said.contains("/restore"),"{said}");
    std::fs::write(work.join("notes"),"draft").unwrap();
    std::fs::write(work.join("send restore revert-9"),"a name").unwrap();
    let said = heard(revert().await).await;
    assert!(said.ends_with(&format!("to the end of turn 0. Send /restore revert-1 in 'Fixture 0' (backplane://thread/{T1}) to bring it back.")),"{said}");
    assert_eq!(notes(),"first");
    // the way back: asked first, with the command to send; nothing is changed by that
    let send = async || rpc(&hub,"turn.start",json!({"thread":T1,"text":"/restore revert"})).await;
    let r = send().await;
    assert!(r["ok"]==false && r.to_string().contains("Fixture 1") && r.to_string().contains("send /restore revert-1 in this thread"),"{r}");
    assert_eq!(notes(),"first");
    let from = len(&hub).await; let r = send().await;
    assert_eq!(r["ok"],true,"{r}");
    assert_eq!(notes(),"draft");
    let said = heard(from).await;
    assert!(said.contains("to before its revert 1.") && !said.contains("before turn"),"{said}");
    ag.shutdown();
}

/// A title with line breaks is one line in the note, and the thread to send the command in is named by its link: two may have the same title.
#[tokio::test(flavor="multi_thread",worker_threads=2)]
async fn the_note_of_a_revert_names_its_thread_on_one_line_and_by_its_link() {
    let bin = dir("sibling-title-bin");
    script(&bin, "claude", RECORDS);
    let (hub, ag, _home, work) = start("sibling-title", |w| base_log(w,2,""), |_| Cli::standin(&bin)).await;
    crate::files::register_for_test(&hub);
    let root = work.to_string_lossy();
    std::fs::write(work.join("notes"), "first").unwrap();
    ag.take_snapshot(T1, &root).await.unwrap();
    crate::files::git::checkpoint_capture(&root,T1,0).await.unwrap();
    std::fs::write(work.join("notes"),"draft").unwrap();
    hub.commit(&json!({"$":"ThreadRenamed","id":T1,"title":"Sam's\r\nnotes\n","at":now_s()})).await.unwrap();
    running(&hub).await;
    let p = json!({"thread":T1,"turn":0}); let _ = rpc(&hub,"git.revert",p.clone()).await;
    let from = len(&hub).await; let r = rpc(&hub,"git.revert",p).await; assert_eq!(r["ok"],true,"{r}");
    let told = |ev: &[Value]| ev.iter().filter(|e| e["thread"]==OTHER).filter_map(|e| e["summary"].as_str()).find(|s| s.contains("put the project back")).map(str::to_string);
    let said = told(&until(&hub,from,5,|ev| told(ev).is_some()).await).expect("the other thread is told");
    assert_eq!(said, format!("'Sam's notes' put the project back to the end of turn 0. Send /restore revert-1 in 'Sam's notes' (backplane://thread/{T1}) to bring it back."));
    ag.shutdown();
}

/// A hardware thread works in the main checkout as well as in its own worktree: it counts in both, and once.
#[tokio::test]
async fn a_thread_that_works_on_the_design_in_main_counts_there_and_in_its_worktree() {
    use crate::files::others::{active,before,Back};
    let bin = dir("design-writer-bin");
    let (hub, ag, _home, work) = start("design-writer", |w| base_log(w,2,""), |_| Cli::standin(&bin)).await;
    let root = work.to_string_lossy();
    ag.take_snapshot(T1, &root).await.unwrap();
    let wt = bin.join("own");
    assert!(std::process::Command::new("git").current_dir(&work).args(["worktree","add","--detach"]).arg(&wt)
        .arg(crate::files::snapshot::snap_ref(T1,1)).status().unwrap().success());
    hub.commit(&json!({"$":"WorktreeSet","id":OTHER,"branch":"","worktree":wt.to_string_lossy(),"at":now_s()})).await.unwrap();
    running(&hub).await;
    let on = async |v: &str| { hub.commit(&json!({"$":"SettingSet","key":crate::agents::design::main_key(OTHER),"value":v,"at":now_s()})).await.unwrap(); };
    let ids = async |dir: &str| active(&hub,T1,dir).await.into_iter().map(|w| w.id).collect::<Vec<_>>();
    assert!(ids(&root).await.is_empty(), "it works in its worktree only");
    on("on").await;
    assert_eq!(ids(&root).await, [OTHER]);
    assert_eq!(ids(&wt.to_string_lossy()).await, [OTHER]);
    assert!(before(&hub,T1,&root,Back::Undo(1),true).await.unwrap_err().contains("Fixture 1"));
    on("").await;
    assert!(ids(&root).await.is_empty());
    // no worktree of its own: the main checkout is its folder, and it is named once
    on("on").await;
    hub.commit(&json!({"$":"WorktreeSet","id":OTHER,"branch":"","worktree":"","at":now_s()})).await.unwrap();
    assert_eq!(ids(&root).await, [OTHER]);
    ag.shutdown();
}
