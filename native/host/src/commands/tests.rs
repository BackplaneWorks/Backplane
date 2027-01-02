//! The thread, project and queue requests against a hub on a seeded log: the events appended, byte for byte what
//! hub's `Change.encode` writes, and the reply. Each test names def it checks.
use crate::{hub::{Cfg, Hub}, presenter::Canned};
use serde_json::{json, Value};
use std::sync::Arc;

const SEED: &str = concat!(
    "{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"proj\",\"root\":\"/work/proj\",\"at\":1}\n",
    "{\"$\":\"ThreadCreated\",\"id\":\"t1\",\"project\":\"p1\",\"title\":\"One\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":2}\n",
    "{\"$\":\"ThreadCreated\",\"id\":\"t2\",\"project\":\"p1\",\"title\":\"Two\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"/work/proj/.backplane/worktrees/w2\",\"provider\":\"claude\",\"model\":\"\",\"at\":3}\n",
    "{\"$\":\"TurnQueued\",\"thread\":\"t1\",\"msg\":\"q1\",\"text\":\"first\",\"at\":4}\n",
    "{\"$\":\"TurnQueued\",\"thread\":\"t1\",\"msg\":\"q2\",\"text\":\"second\",\"at\":4}\n",
    "{\"$\":\"AskOpened\",\"id\":\"a1\",\"thread\":\"t1\",\"kind\":\"approval\",\"tool\":\"Bash\",\"detail\":\"ls\",\"options\":\"\",\"at\":5}\n",
    "{\"$\":\"AskOpened\",\"id\":\"a2\",\"thread\":\"t1\",\"kind\":\"plan\",\"tool\":\"ExitPlanMode\",\"detail\":\"\",\"options\":\"\",\"at\":5}\n",
    "{\"$\":\"WorkSet\",\"thread\":\"t1\",\"kind\":\"bg\",\"rows\":\"b1\\tx\",\"at\":5}\n",
    "{\"$\":\"ThreadSnoozed\",\"id\":\"t1\",\"until\":99999999999,\"at\":5}\n");

async fn hub(name: &str) -> crate::hub::TestHub {
    let dir = crate::plat::tmp::dir(&format!("cmds-{name}"));
    std::fs::write(dir.join("events.jsonl"), SEED).unwrap(); std::fs::write(dir.join("token"), "tok").unwrap();
    let h = Hub::start(Cfg { home: dir.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    rec(); super::worktree::SUPPRESS.store(true, std::sync::atomic::Ordering::Relaxed); // the worktree job reports on its own, later: tested by itself below
    super::start(h.clone()); crate::hub::TestHub { hub: h, _tmp: dir }
}
/// the request, then the log lines it appended (the `at` stamp blanked) and the reply
async fn ask(h: &Arc<Hub>, m: &str, p: Value) -> (Vec<Value>, Value) {
    let n0 = h.store.len(); let (mut c, _) = h.connect(true); ASKED.with(|a| *a.borrow_mut() = Some(h.clone()));
    let out = h.request(&mut c, &json!({"id":7,"m":m,"p":p})).await;
    let ev = h.store.range(n0, h.store.len()).unwrap().iter().map(|l| { let mut v: Value = serde_json::from_str(l).unwrap(); if v.get("at").is_some() { v["at"] = json!(0) } v })
        .collect();
    (ev, out[0].clone())
}
fn ok() -> Value { json!({"t":"reply","id":7,"ok":true}) }

// Archive is Settle (state/mod.rs): an older client's Archive settles the thread and logs no archive.
// Retire (delete): the asks that wait on the process close (a plan stays), the bg rows clear
#[tokio::test] async fn archive_settles_and_delete_closes_asks_and_clears_background_rows() {
    let h = hub("archive").await;
    let (e, r) = ask(&h, "thread.archive", json!({"thread":"t1"})).await; assert_eq!(r, ok());
    assert_eq!(e[0], json!({"$":"ThreadSettled","id":"t1","manual":true,"at":0}));
    assert!(!e.iter().any(|x| x["$"] == "ThreadArchived"), "{e:?}");
    let (e, _) = ask(&h, "thread.delete", json!({"thread":"t1"})).await;
    assert_eq!(e, vec![json!({"$":"ThreadDeleted","id":"t1","at":0}), json!({"$":"AskClosed","id":"a1","answer":"","at":0}),
        json!({"$":"WorkSet","thread":"t1","kind":"watch","rows":"","at":0}),
        json!({"$":"PendingChanged","thread":"t1","count":1,"at":0})], "Pend.fix: the plan ask stays open");
    let (e, _) = ask(&h, "thread.delete", json!({"thread":"t2"})).await;
    assert_eq!(e, vec![json!({"$":"ThreadDeleted","id":"t2","at":0}), json!({"$":"WorkSet","thread":"t2","kind":"watch","rows":"","at":0})]);
    // a command still at work keeps its row: the agents module ends it, and a hub that ends before that finds it by the row
    mk(&h, "t9").await; h.commit(&json!({"$":"WorkSet","thread":"t9","kind":"watch","rows":"w1\twatching","at":1})).await.unwrap();
    let (e, _) = ask(&h, "thread.delete", json!({"thread":"t9"})).await; assert_eq!(e, vec![json!({"$":"ThreadDeleted","id":"t9","at":0})]);
}
// Hub.thread_parent: same project, alive, no cycle
#[tokio::test] async fn reparent_checks_the_ancestry() {
    let h = hub("tree").await;
    let (e, r) = ask(&h, "thread.reparent", json!({"thread":"t2","parent":"t1"})).await; assert_eq!(r, ok());
    assert_eq!(e, vec![json!({"$":"ThreadParentSet","id":"t2","parent":"t1","at":0}), json!({"$":"SettingSet","key":"thread.tree.t1","value":"1","at":0})]);
    // the ThreadParentSet is logged: a cycle is refused now
    let (e, r) = ask(&h, "thread.reparent", json!({"thread":"t1","parent":"t2"})).await; assert!(e.is_empty()); assert!(r["error"].as_str().unwrap().starts_with("Parent must be a live conversation"));
    let (e, r) = ask(&h, "thread.detach", json!({"thread":"t2"})).await; assert_eq!(r, ok()); assert_eq!(e, vec![json!({"$":"ThreadParentSet","id":"t2","parent":"","at":0})]);
    let (_, r) = ask(&h, "thread.reparent", json!({"thread":"t2","parent":"ghost"})).await; assert_eq!(r["ok"], false);
}
// Hub.thread_create.*
#[tokio::test] async fn thread_create_makes_a_thread_with_the_settings_defaults() {
    let h = hub("create").await;
    let (e, r) = ask(&h, "thread.create", json!({"project":"p1"})).await; assert_eq!(r["ok"], true); let th = r["thread"].as_str().unwrap().to_string(); assert!(th.starts_with('t'));
    assert_eq!(e[0], json!({"$":"ThreadCreated","id":th,"project":"p1","title":"New thread","env":"worktree","branch":"","worktree":"","provider":"claude","model":"","at":0}));
    let (e, _) = ask(&h, "thread.create", json!({"project":"p1","title":"Mine","env":"local","provider":"codex","model":"m"})).await;
    assert_eq!(e[0]["env"], "local"); assert_eq!(e[0]["title"], "Mine"); assert_eq!(e[0]["provider"], "codex");
    let (e, r) = ask(&h, "thread.create", json!({"project":"p1","parent":"t1"})).await; assert_eq!(r["ok"], true);
    assert!(e.iter().any(|v| v["$"] == "ThreadParentSet" && v["parent"] == "t1") && e.iter().any(|v| v["key"] == "thread.tree.t1"));
    let (e, r) = ask(&h, "thread.create", json!({"project":"p1","parent":"ghost"})).await; assert!(e.is_empty()); assert!(r["error"].as_str().unwrap().starts_with("Subthread parent"));
    let key = "0123456789abcdef0123456789abcdef";
    let (_, r) = ask(&h, "thread.create", json!({"project":"p1","creationKey":key})).await; assert_eq!(r["thread"], format!("improvement-{key}"));
    let (e, r) = ask(&h, "thread.create", json!({"project":"p1","creationKey":key})).await; assert!(e.is_empty()); assert_eq!(r["thread"], format!("improvement-{key}"));
    // a subthread asked for twice by its name (a linked machine's second try) is one; without a name (an older machine's) each is its own
    let p = json!({"project":"p1","parent":"t1","clientKey":key}); let (e, r) = ask(&h, "thread.create", p.clone()).await;
    assert!(e[0]["id"] == format!("tp-{key}") && e.iter().any(|v| v["$"] == "ThreadParentSet" && v["parent"] == "t1"), "{e:?}");
    let (e, again) = ask(&h, "thread.create", p).await; assert!(e.is_empty()); assert_eq!((&again["thread"], &again["again"]), (&r["thread"], &json!(true)));
    let (e, r) = ask(&h, "thread.create", json!({"project":"p1","parent":"ghost","clientKey":"f".repeat(32)})).await; assert!(e.is_empty()); assert_eq!(r["ok"], false);
    let (_, r) = ask(&h, "thread.create", json!({"project":"p1","creationKey":"short"})).await; assert_eq!(r["error"], "Choose an existing project and retry this request.");
}

async fn say(h: &Arc<Hub>, th: &str, role: &str, text: &str, n: u32) { h.commit(&json!({"$":"MessagePosted","thread":th,"msg":format!("m{n}"),"role":role,"text":text,"at":10})).await.unwrap(); }

// Hub.modes: what the request leaves out stays; naming a model holds the old work (Config.hold)
#[tokio::test] async fn modes_keep_what_is_left_out_and_a_model_choice_holds_waiting_work() {
    let h = hub("modes").await;
    let (e, r) = ask(&h, "thread.modes", json!({"thread":"t1","runtime":"auto","interaction":"plan","model":"opus"})).await; assert_eq!(r, ok());
    assert_eq!(e, vec![json!({"$":"ModesSet","id":"t1","runtime":"auto","interaction":"plan","model":"opus","at":0}), json!({"$":"SettingSet","key":"thread.config.hold.t1","value":"on","at":0}),
        json!({"$":"SettingSet","key":"account.failover.preference.t1","value":"","at":0}), json!({"$":"SettingSet","key":"fallback.intent.t1","value":"","at":0})]);
    let (e, _) = ask(&h, "thread.modes", json!({"thread":"t1","runtime":"nonsense"})).await;
    assert_eq!(e[0], json!({"$":"ModesSet","id":"t1","runtime":"full-access","interaction":"plan","model":"opus","at":0}));
    let (e, r) = ask(&h, "thread.planonce", json!({"thread":"t1","on":true})).await; assert_eq!(r, ok());
    assert!(e.iter().any(|x| x["$"] == "SettingSet" && x["key"] == "plan.once.t1" && x["value"] == "1"));
    let (e, r) = ask(&h, "thread.modes", json!({"thread":"t1","interaction":"plan"})).await; assert_eq!(r, ok());
    assert!(e.iter().any(|x| x["$"] == "SettingSet" && x["key"] == "plan.once.t1" && x["value"] == ""), "switching to always-plan clears plan.once");
}
// Hub.switch.as + Switch.changes: between turns only; the new provider gets what it missed
#[tokio::test] async fn a_provider_switch_hands_over_what_the_new_one_missed() {
    let h = hub("switch").await;
    h.commit(&json!({"$":"TurnChanged","thread":"t2","state":"running","at":9})).await.unwrap();
    let (e, r) = ask(&h, "thread.provider", json!({"thread":"t2","provider":"codex"})).await; assert!(e.is_empty()); assert_eq!(r["error"], "a provider changes between turns: stop this one first");
    let (e, r) = ask(&h, "thread.provider", json!({"thread":"t1","provider":"claude"})).await; assert_eq!(r, ok()); assert_eq!(e.len(), 1, "the same provider only holds the old work: {e:?}"); // t1 waits (two queued messages): the hold
    // the same provider naming a model and an effort (the picker pressed an agent, then a model, before the first came back): they are set, with the hold
    let (e, r) = ask(&h, "thread.provider", json!({"thread":"t1","provider":"claude","model":"haiku","effort":"low"})).await; assert_eq!(r, ok());
    assert_eq!(e.iter().map(|v| v["$"].as_str().unwrap()).collect::<Vec<_>>()[..2], ["ModesSet", "SettingSet"], "{e:?}"); assert_eq!(e[0]["model"], "haiku"); assert_eq!(e[1]["value"], "low");
    let (e, _) = ask(&h, "thread.provider", json!({"thread":"t1","provider":"claude","model":"opus"})).await; assert_eq!(e.iter().filter(|v| v["$"] == "ModesSet").count(), 1);
    say(&h, "t1", "user", "make a board", 1).await; say(&h, "t1", "assistant", "done", 2).await;
    let (e, r) = ask(&h, "thread.provider", json!({"thread":"t1","provider":"grok","model":"grok-4.5","effort":"high"})).await; assert_eq!(r, ok());
    assert_eq!(e[0]["$"], "ProviderSet"); assert_eq!(e[0]["provider"], "grok"); assert_eq!(e[0]["model"], "grok-4.5");
    assert_eq!(e[1], json!({"$":"SettingSet","key":"effort.t1","value":"high","at":0}));
    assert_eq!(e[2]["$"], "TurnQueued"); assert!(e[2]["msg"].as_str().unwrap().starts_with("handoff:switch:"));
    let text = e[2]["text"].as_str().unwrap();
    assert!(text.starts_with("[Backplane] This thread was worked on with claude until now; you (grok) take it over. Its conversation so far, oldest first:\n\nUser: make a board\n\nAssistant: done\n\n[End of the handed-over context."), "{text}");
    let last = e.iter().find(|v| v["$"] == "ActivityLogged").unwrap(); assert_eq!(last["summary"], "Now on grok; it gets what it missed with the next message");
    // State.switch.n: the provider left keeps how many entries it had seen, so going back hands over only what happened meanwhile (Backplane's own switch notes are not that)
    say(&h, "t1", "assistant", "grok routed it", 3).await;
    let (e, r) = ask(&h, "thread.provider", json!({"thread":"t1","provider":"claude"})).await; assert_eq!(r, ok());
    let q = e.iter().find(|v| v["$"] == "TurnQueued").expect("the switch back hands over what claude missed");
    let text = q["text"].as_str().unwrap();
    assert!(text.starts_with("[Backplane] This thread went on with grok since you (claude) last took part. What happened meanwhile, oldest first:\n\nAssistant: grok routed it\n\n[End"), "{text}");
    assert!(!text.contains("User: make a board"), "claude had seen the first two entries: {text}");
    assert_eq!(e.iter().find(|v| v["$"] == "ActivityLogged").unwrap()["summary"], "Now on claude; it gets what it missed with the next message");
    // nothing missed but the switch notes: no handoff and no suffix
    let (e, _) = ask(&h, "thread.provider", json!({"thread":"t1","provider":"grok"})).await; assert!(!e.iter().any(|v| v["$"] == "TurnQueued"), "grok missed only the switch notes: {e:?}");
    assert_eq!(e.iter().find(|v| v["$"] == "ActivityLogged").unwrap()["summary"], "Now on grok");
}
// a picker's Set: the model, its effort, its speed and the approvals in one commit, for the same agent and for another one; what is not named stays
#[tokio::test] async fn a_model_is_set_with_its_effort_speed_and_approvals_in_one_commit() {
    let h = hub("modelset").await;
    let set = |k: &str, v: &str| json!({"$":"SettingSet","key":format!("{k}.t1"),"value":v,"at":0});
    let (e, r) = ask(&h, "thread.modes", json!({"thread":"t1","model":"haiku","effort":"low","speed":"fast","runtime":"auto"})).await; assert_eq!(r, ok());
    assert_eq!((&e[0]["$"], &e[0]["model"], &e[0]["runtime"]), (&json!("ModesSet"), &json!("haiku"), &json!("auto")));
    assert!(e.contains(&set("effort", "low")) && e.contains(&set("speed", "fast")), "{e:?}");
    let (e, _) = ask(&h, "thread.modes", json!({"thread":"t1","model":"opus"})).await;
    assert!(!e.iter().any(|v| v["key"] == "effort.t1" || v["key"] == "speed.t1"), "not named, not touched: {e:?}");
    let (e, r) = ask(&h, "thread.provider", json!({"thread":"t1","provider":"grok","model":"grok-4.5","effort":"high","speed":"warp","runtime":"approval-required"})).await; assert_eq!(r, ok());
    assert_eq!((&e[0]["$"], &e[0]["provider"], &e[0]["model"]), (&json!("ProviderSet"), &json!("grok"), &json!("grok-4.5")));
    assert!(e.contains(&set("effort", "high")) && e.contains(&set("speed", "")), "a speed nobody knows is Normal: {e:?}");
    let m = e.iter().find(|v| v["$"] == "ModesSet").unwrap(); assert_eq!((&m["runtime"], &m["model"]), (&json!("approval-required"), &json!("grok-4.5")));
    let (e, _) = ask(&h, "thread.provider", json!({"thread":"t1","provider":"codex"})).await;
    assert!(!e.iter().any(|v| v["$"] == "ModesSet" || v["key"] == "speed.t1"), "{e:?}");
}
// Hub.fork / Hub.back: a fork records its source and carries the conversation as handed-over context
#[tokio::test] async fn a_fork_carries_the_conversation_and_comes_back_into_its_source() {
    let h = hub("fork").await;
    say(&h, "t1", "user", "hello", 1).await;
    let (e, r) = ask(&h, "thread.fork", json!({"thread":"t1"})).await; assert_eq!(r["ok"], true); let th = r["thread"].as_str().unwrap().to_string();
    assert_eq!(e[0], json!({"$":"ThreadCreated","id":th,"project":"p1","title":"Fork: One","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":0}));
    assert_eq!(e[1], json!({"$":"SettingSet","key":format!("account.thread.{th}.claude"),"value":"{\"id\":\"\",\"epoch\":0}","at":0}), "Accounts.created follows the thread");
    assert_eq!(e[2], json!({"$":"ModesSet","id":th,"runtime":"full-access","interaction":"default","model":"","at":0}));
    assert_eq!(e[3], json!({"$":"ThreadForked","id":th,"source":"t1","at":0}));
    assert_eq!((e[4]["key"].as_str().unwrap(), e[5]["key"].as_str().unwrap()), (format!("account.thread.{th}.claude").as_str(), format!("account.thread.{th}.codex").as_str()));
    assert_eq!(e[6]["msg"], "handoff:t1"); assert!(e[6]["text"].as_str().unwrap().contains("This thread is a fork of \"One\" (t1)") && e[6]["text"].as_str().unwrap().contains("User: hello"));
    { let mut fo = super::fold::Fold::default(); fo.sync(&h.store).unwrap(); assert!(!fo.waiting(&th), "handed-over context alone does not wait for a turn"); assert_eq!(fo.forks[&th], "t1"); }
    assert_eq!(e[7]["summary"], "Forked into \"Fork: One\""); assert_eq!(e[7]["thread"], "t1");
    assert!(e[8]["summary"].as_str().unwrap().starts_with("working in the project folder with \"One\""));
    let (e, r) = ask(&h, "thread.back", json!({"thread":th})).await; assert_eq!(r, ok());
    assert_eq!(e[0]["thread"], "t1"); assert!(e[0]["msg"].as_str().unwrap().starts_with(&format!("handoff:back:{th}:")));
    assert_eq!(e[1]["summary"], "The work of \"Fork: One\" goes with the next message"); assert_eq!(e[2]["thread"], th); assert_eq!(e[2]["summary"], "Brought back to \"One\"");
    let (_, r) = ask(&h, "thread.back", json!({"thread":"t1"})).await; assert_eq!(r["error"], "this thread is not a fork");
    let (_, r) = ask(&h, "thread.fork", json!({"thread":"ghost"})).await; assert_eq!(r["error"], "no such thread");
}

fn tmp(name: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::named(&format!("fs-{name}"), name) }
// Hub.project_add: a project once, with a first thread; its folder again is refused; removed, it comes back
#[tokio::test] async fn a_folder_becomes_a_project_once_and_a_removed_one_comes_back() {
    let h = hub("padd").await; let d = tmp("proj");
    let (e, r) = ask(&h, "project.create", json!({"path": format!("{}/", d.to_str().unwrap())})).await; // project.add itself is answered by hub.rs before the registry (the lead drops that line) assert_eq!(r["ok"], true); let th = r["thread"].as_str().unwrap().to_string();
    assert_eq!(e[0]["$"], "ProjectCreated"); assert_eq!(e[0]["root"], d.to_str().unwrap()); assert_eq!(e[0]["title"], d.file_name().unwrap().to_str().unwrap());
    assert_eq!(e[1]["$"], "ThreadCreated"); assert_eq!(e[1]["id"], r["thread"]); assert_eq!(e[1]["project"], e[0]["id"]);
    let pid = e[0]["id"].as_str().unwrap().to_string();
    let (e2, r) = ask(&h, "project.create", json!({"path": d.to_str().unwrap()})).await; assert!(e2.is_empty()); assert_eq!(r["ok"], false);
    let (_, r) = ask(&h, "project.create", json!({"path": d.to_str().unwrap()})).await; assert_eq!(r["error"], format!("already a project: {}", d.display()));
    ask(&h, "project.rename", json!({"project":pid,"title":"Amp board"})).await;
    ask(&h, "project.remove", json!({"project":pid})).await;
    let (e, r) = ask(&h, "project.create", json!({"path": d.to_str().unwrap()})).await; assert_eq!(r, ok()); assert_eq!(e[0]["id"], pid); assert_eq!(e.iter().filter(|v| v["$"] == "ThreadCreated").count(), 0);
    assert_eq!(e[0]["title"], "Amp board", "it comes back with the name it had, not its folder's");
    let (_, r) = ask(&h, "project.create", json!({"path": "  "})).await; assert_eq!(r["error"], "no folder given");
    let (_, r) = ask(&h, "project.new", json!({"path": d.join("fresh").to_str().unwrap()})).await; assert_eq!(r["ok"], true); assert!(d.join("fresh").is_dir());
    // a folder that is already there: project.new refuses and says why at the top of the reply; setup's `orAdd` adds it instead
    let old = tmp("proj-there");
    let (e, r) = ask(&h, "project.new", json!({"path": old.to_str().unwrap()})).await; assert!(e.is_empty()); assert_eq!(r["ok"], false); assert!(r["error"].as_str().unwrap_or("").starts_with("already exists"), "{r}");
    let (e, r) = ask(&h, "project.new", json!({"path": old.to_str().unwrap(), "orAdd": true})).await; assert_eq!(r["ok"], true, "{r}"); assert_eq!(e[0]["$"], "ProjectCreated"); assert!(e[0]["root"].as_str().unwrap_or("").ends_with("proj-there"), "{e:?}");
    let (_, r) = ask(&h, "project.new", json!({"path": d.join("fresh2").to_str().unwrap(), "orAdd": true})).await; assert_eq!(r["ok"], true); assert!(d.join("fresh2").is_dir(), "a new path is still made");
    // a phone's (data/1) add: the project alone, its New thread screen makes the first thread
    let p = tmp("proj-phone");
    let (e, r) = ask(&h, "project.create", json!({"path": p.to_str().unwrap(), "starter": false})).await; assert_eq!(r["ok"], true, "{r}");
    assert_eq!((e.len(), e[0]["$"].as_str()), (1, Some("ProjectCreated")), "{e:?}");
}

// /project (`project.new` with `empty`): a new folder is made, an empty one that is there is used, one that holds something is refused saying where;
// `text` is the first thread's first message (no agent module here: the project stands, the reply says the message did not go)
#[tokio::test] async fn slash_project_uses_an_empty_folder_and_refuses_a_full_one() {
    let h = hub("pslash").await; let d = tmp("slash");
    let (e, r) = ask(&h, "project.new", json!({"path": d.join("puck").to_str().unwrap(), "empty": true})).await; assert_eq!(r["ok"], true, "{r}"); assert!(d.join("puck").is_dir());
    assert_eq!((e[0]["$"].as_str(), e[1]["$"].as_str()), (Some("ProjectCreated"), Some("ThreadCreated"))); assert!(r["thread"].is_string());
    std::fs::create_dir_all(d.join("bare")).unwrap();
    let (e, r) = ask(&h, "project.new", json!({"path": d.join("bare").to_str().unwrap(), "empty": true})).await; assert_eq!(r["ok"], true, "an empty folder is used: {r}"); assert_eq!(e[0]["$"], "ProjectCreated");
    std::fs::create_dir_all(d.join("full")).unwrap(); std::fs::write(d.join("full/notes.txt"), "x").unwrap();
    let (e, r) = ask(&h, "project.new", json!({"path": d.join("full").to_str().unwrap(), "empty": true})).await; assert!(e.is_empty()); assert_eq!(r["ok"], false);
    assert!(r["error"].as_str().unwrap().contains("not empty"), "{r}"); assert!(r["result"]["exists"].as_str().unwrap().ends_with("/full"), "{r}");
    std::fs::write(d.join("afile"), "x").unwrap();
    let (_, r) = ask(&h, "project.new", json!({"path": d.join("afile").to_str().unwrap(), "empty": true})).await; assert_eq!(r["error"], format!("{} is there and is not a folder.", crate::plat::tmp::sl(d.join("afile").display().to_string())), "the folder as the person reads it (Windows: C:/..., never Git's sh's /tmp/...): {r}");
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let ro = d.join("ro"); std::fs::create_dir_all(&ro).unwrap(); std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
        if std::fs::write(ro.join("probe"), "").is_err() { // not root
            let (_, r) = ask(&h, "project.new", json!({"path": ro.join("x").to_str().unwrap(), "empty": true})).await; assert!(r["error"].as_str().unwrap().starts_with("No permission"), "{r}"); }
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap(); }
    let (_, r) = ask(&h, "project.new", json!({"path": d.join("withmsg").to_str().unwrap(), "empty": true, "text": "Build a sensor puck"})).await; assert_eq!(r["ok"], true, "{r}");
    assert!(r["note"].as_str().unwrap_or("").contains("first message did not go"), "no agents here: {r}");
}

fn git_repo(name: &str) -> crate::plat::tmp::TempDir {
    let d = tmp(name); let p = d.to_str().unwrap().to_string();
    let g = |a: &[&str]| assert!(std::process::Command::new("git").args(a).current_dir(&p).env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t").env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@t").output().unwrap().status.success());
    g(&["init", "-q"]); std::fs::write(d.join("f"), "x").unwrap(); g(&["add", "."]); g(&["commit", "-qm", "x"]); d
}
/// The agents module as a recorder: (call, thread, text). One for the process (the seam is global), so each test asks about its own threads.
struct Rec(std::sync::Mutex<Vec<(&'static str, String, String)>>);
impl super::seam::Seam for Rec {
    fn stop<'a>(&'a self, th: &'a str) -> crate::api::Fut<'a, ()> { Box::pin(async move { self.0.lock().unwrap().push(("stop", th.into(), String::new())) }) }
    // agents' interrupt contract: a running turn ends as interrupted (TurnChanged), logged by the hub that holds the thread
    fn interrupt<'a>(&'a self, th: &'a str) -> crate::api::Fut<'a, ()> { Box::pin(async move {
        self.0.lock().unwrap().push(("interrupt", th.into(), String::new()));
        let hub = interrupt_hubs().lock().unwrap().get(th).cloned(); if let Some(h) = hub { let _ = h.commit(&json!({"$":"TurnChanged","thread":th,"state":"interrupted","at":10})).await; } }) }
    fn start_queued<'a>(&'a self, th: &'a str, text: &'a str) -> crate::api::Fut<'a, Result<(), String>> { Box::pin(async move { self.0.lock().unwrap().push(("start_queued", th.into(), text.into())); refusal(th) }) }
    fn steer<'a>(&'a self, th: &'a str, text: &'a str, with: Vec<Value>) -> crate::api::Fut<'a, Result<(), String>> { self.one("steer", th, text, with) }
    fn start_one<'a>(&'a self, th: &'a str, text: &'a str, with: Vec<Value>) -> crate::api::Fut<'a, Result<(), String>> { self.one("start_one", th, text, with) }
}
impl Rec {
    // agents' contract: `with` is logged when the agent takes the words, so not when it refuses; when it stops, nobody knows
    fn one<'a>(&'a self, call: &'static str, th: &'a str, text: &'a str, with: Vec<Value>) -> crate::api::Fut<'a, Result<(), String>> {
        let h = ASKED.with(|a| a.borrow().clone());
        Box::pin(async move { self.0.lock().unwrap().push((call, th.into(), text.into())); let r = refusal(th);
            if r.as_ref().map_or_else(|e| e == crate::agents::UNSURE, |_| true) { h.unwrap().commit_many(&with).await.unwrap(); } r }) }
}
thread_local! { /** the hub of this test's last `ask` */ static ASKED: std::cell::RefCell<Option<Arc<Hub>>> = const { std::cell::RefCell::new(None) }; }
/// What the agent says to words for this thread, when it does not take them.
fn refusals() -> &'static std::sync::Mutex<std::collections::HashMap<String, String>> { static M: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, String>>> = std::sync::OnceLock::new(); M.get_or_init(Default::default) }
fn refusal(th: &str) -> Result<(), String> { refusals().lock().unwrap().get(th).cloned().map_or(Ok(()), Err) }
fn refuse(th: &str, why: &str) { refusals().lock().unwrap().insert(th.into(), why.into()); }
fn interrupt_hubs() -> &'static std::sync::Mutex<std::collections::HashMap<String, Arc<Hub>>> { static M: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, Arc<Hub>>>> = std::sync::OnceLock::new(); M.get_or_init(Default::default) }
fn rec() -> &'static Arc<Rec> { static R: std::sync::OnceLock<Arc<Rec>> = std::sync::OnceLock::new(); R.get_or_init(|| { let r = Arc::new(Rec(Default::default())); super::seam::inject(Some(r.clone())); r }) }
fn calls(th: &str) -> Vec<(&'static str, String)> { rec().0.lock().unwrap().iter().filter(|c| c.1 == th).map(|c| (c.0, c.2.clone())).collect() }
async fn settled(h: &Arc<Hub>, n0: usize, want: usize) -> Vec<Value> {
    // waits for the events the job owes (every caller's are due), up to 180 s: 5 s ran out in a land gate whose hub took 31 s just to start
    let end = std::time::Instant::now() + std::time::Duration::from_secs(180);
    while h.store.len() < n0 + want && std::time::Instant::now() < end { tokio::time::sleep(std::time::Duration::from_millis(40)).await }
    h.store.range(n0, h.store.len()).unwrap().iter().map(|l| serde_json::from_str(l).unwrap()).collect()
}
// Copy.git.wt: on a copy of a log the job runs on "/": the thread is told at once that it uses the project folder, and git writes nothing
#[tokio::test] async fn on_a_copy_the_worktree_job_skips_at_once_and_writes_no_git() {
    let h = hub("wtcopy").await; let repo = git_repo("wtcopy-repo");
    h.commit(&json!({"$":"ProjectCreated","id":"pr","title":"r","root":repo.to_str().unwrap(),"at":9})).await.unwrap();
    h.commit(&json!({"$":"ThreadCreated","id":"tc","project":"pr","title":"x","env":"worktree","branch":"","worktree":"","provider":"claude","model":"","at":9})).await.unwrap();
    let fold = Arc::new(tokio::sync::Mutex::new(super::fold::Fold::default()));
    let n0 = h.store.len();
    super::worktree::spawn_with(true, h.clone(), fold, "tc".into(), repo.to_str().unwrap().into(), "auto".into(), String::new(), "claude".into(), String::new(), Default::default());
    let ev = settled(&h, n0, 2).await;
    assert_eq!(ev[0]["$"], "ActivityLogged"); assert_eq!(ev[0]["summary"], "working in the project folder: not a git repository"); assert_eq!(ev[0]["kind"], "git"); assert_eq!(ev[0]["tone"], "info");
    assert_eq!(ev[1]["$"], "WorktreeSkipped"); assert_eq!(ev[1]["id"], "tc");
    assert!(!repo.join(".backplane").exists(), "no worktree was made"); assert!(!repo.join(".git/info/exclude").to_str().map_or(false, |p| std::fs::read_to_string(p).unwrap_or_default().contains(".backplane")));
}
// A project removed while a thread's worktree is still being made: the worktree is recorded, the waiting message stays where it is. The end of the making is
// held by the fold it reads (a slow checkout would need a filter, and the hub runs none of a repository's own)
#[tokio::test] async fn a_worktree_that_is_ready_after_its_project_was_removed_starts_nothing() {
    for removed in [false, true] {
        let h = hub(&format!("wtgone{removed}")).await; let repo = git_repo("wtgone-repo"); let th = format!("tg{removed}");
        h.commit(&json!({"$":"ProjectCreated","id":"pr","title":"r","root":repo.to_str().unwrap(),"at":9})).await.unwrap();
        h.commit(&json!({"$":"ThreadCreated","id":th,"project":"pr","title":"x","env":"worktree","branch":"","worktree":"","provider":"claude","model":"","at":9})).await.unwrap();
        h.commit(&json!({"$":"TurnQueued","thread":th,"msg":"m1","text":"the first message","at":9})).await.unwrap(); rec();
        let fold = Arc::new(tokio::sync::Mutex::new(super::fold::Fold::default())); let n0 = h.store.len(); let held = fold.clone().lock_owned().await;
        super::worktree::spawn_with(false, h.clone(), fold, th.clone(), repo.to_str().unwrap().into(), "auto".into(), String::new(), "claude".into(), String::new(), Default::default());
        let made = || std::fs::read_dir(repo.join(".backplane/worktrees")).into_iter().flatten().flatten().any(|e| e.path().join("f").exists());
        let end = std::time::Instant::now() + std::time::Duration::from_secs(60); while !made() { assert!(std::time::Instant::now() < end, "the worktree is made"); tokio::time::sleep(std::time::Duration::from_millis(20)).await }
        if removed { h.commit(&json!({"$":"ProjectRemoved","id":"pr","at":10})).await.unwrap(); }
        drop(held); let ev = settled(&h, n0, 2 + removed as usize).await; assert!(ev.iter().any(|e| e["$"] == "WorktreeSet"), "{ev:?}");
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(calls(&th), if removed { vec![] } else { vec![("start_queued", "the first message".to_string())] }, "removed {removed}");
    }
}
// Hub.job.ready: the report lands, the waiting messages start through the agents seam, and a stale report (another provider now) does not start them
#[tokio::test] async fn a_made_worktree_is_recorded_and_the_waiting_messages_start() {
    let h = hub("wtreal").await; let repo = git_repo("wtreal-repo");
    h.commit(&json!({"$":"ProjectCreated","id":"pr","title":"r","root":repo.to_str().unwrap(),"at":9})).await.unwrap();
    for th in ["t11", "t22"] { h.commit(&json!({"$":"ThreadCreated","id":th,"project":"pr","title":"x","env":"worktree","branch":"","worktree":"","provider":"claude","model":"","at":9})).await.unwrap(); }
    let fold = Arc::new(tokio::sync::Mutex::new(super::fold::Fold::default()));
    for (m, x) in [("w1", "hello"), ("w2", "there")] { h.commit(&json!({"$":"TurnQueued","thread":"t11","msg":m,"text":x,"at":9})).await.unwrap(); }
    h.commit(&json!({"$":"TurnQueued","thread":"t22","msg":"w3","text":"queued too","at":9})).await.unwrap();
    let n0 = h.store.len();
    super::worktree::spawn_with(false, h.clone(), fold.clone(), "t11".into(), repo.to_str().unwrap().into(), "auto".into(), String::new(), "claude".into(), String::new(), Default::default());
    let ev = settled(&h, n0, 2).await;
    assert_eq!(ev[0]["$"], "WorktreeSet", "{ev:?}"); assert!(ev[0]["worktree"].as_str().unwrap().contains("/.backplane/worktrees/backplane-"), "{}", ev[0]); assert!(std::path::Path::new(ev[0]["worktree"].as_str().unwrap()).is_dir());
    assert_eq!(ev[1]["$"], "ActivityLogged"); assert!(ev[1]["summary"].as_str().unwrap().starts_with("worktree "));
    assert_eq!(calls("t11"), vec![("start_queued", "hello\n\nthere".to_string())]);
    // the thread changed provider while the job ran: the change is kept, nothing starts
    let n1 = h.store.len();
    h.commit(&json!({"$":"ProviderSet","id":"t22","provider":"codex","model":"","at":10})).await.unwrap();
    super::worktree::spawn_with(false, h.clone(), fold, "t22".into(), repo.to_str().unwrap().into(), "auto".into(), String::new(), "claude".into(), String::new(), Default::default());
    let ev = settled(&h, n1 + 1, 2).await; assert_eq!(ev[0]["$"], "WorktreeSet");
    assert_eq!(calls("t22"), vec![], "a stale report starts nothing");
}

async fn mk(h: &Arc<Hub>, th: &str) { h.commit(&json!({"$":"ThreadCreated","id":th,"project":"p1","title":"x","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":9})).await.unwrap(); }
async fn queue(h: &Arc<Hub>, th: &str, msg: &str, text: &str) { h.commit(&json!({"$":"TurnQueued","thread":th,"msg":msg,"text":text,"at":9})).await.unwrap(); }
/// Remove, Edit (which removes it), a move and Steer of a message that is not in the queue any more: refused in the same words, and nothing is logged.
#[tokio::test] async fn a_message_that_left_the_queue_is_not_removed_moved_or_sent_again() {
    let h = hub("notwaiting").await; let no = json!({"t":"reply","id":7,"ok":false,"error":"That message is no longer waiting in the queue."});
    let (e, r) = ask(&h, "queue.edit", json!({"thread":"t1","msg":"q2","text":"other"})).await; assert_eq!((e.len(), r), (1, ok()));
    let (e, r) = ask(&h, "queue.move", json!({"thread":"t1","msg":"q2","to":0})).await; assert_eq!((e.len(), r), (1, ok()));
    let (e, r) = ask(&h, "queue.remove", json!({"thread":"t1","msg":"q2"})).await; assert_eq!((e, r), (vec![json!({"$":"QueueRemoved","thread":"t1","msg":"q2","at":0})], ok()));
    h.commit(&json!({"$":"QueueTaken","thread":"t1","at":9})).await.unwrap(); // the turn that took what was left
    for m in ["q1", "q2"] { for (what, p) in [("queue.remove", json!({"thread":"t1","msg":m})), ("queue.edit", json!({"thread":"t1","msg":m,"text":"x"})), ("queue.move", json!({"thread":"t1","msg":m,"to":0})), ("queue.steer", json!({"thread":"t1","msg":m}))] {
        assert_eq!(ask(&h, what, p).await, (vec![], no.clone()), "{what} {m}");
    } }
}
/// A message sent from the queue that the agent does not take: the answer is the agent's reason and the message waits again, same id, same place. When the agent
/// stopped with it in its hands nobody knows: the answer says so and nothing is put back. Resume the same way, with the hold it cleared.
#[tokio::test] async fn what_the_agent_does_not_take_from_the_queue_waits_there_again() {
    let h = hub("refused").await; let rows = |th: &str| { let mut f = super::fold::Fold::default(); f.sync(&h.store).unwrap(); (f.queue(th).to_vec(), f.setting(&format!("thread.config.hold.{th}")).to_string()) };
    let three = |a: &str, b: &str, c: &str| [a, b, c].map(|m| (m.to_string(), format!("text {m}"))).to_vec();
    for (th, running, msg, call) in [("rf1", false, "b", "start_one"), ("rf2", true, "a", "steer"), ("rf3", false, "c", "start_one")] {
        mk(&h, th).await; for m in ["a", "b", "c"] { queue(&h, th, m, &format!("text {m}")).await }
        if running { h.commit(&json!({"$":"TurnChanged","thread":th,"state":"running","at":9})).await.unwrap(); }
        refuse(th, "the thread's turn is running");
        let (e, r) = ask(&h, "queue.steer", json!({"thread":th,"msg":msg})).await;
        assert_eq!(r, json!({"t":"reply","id":7,"ok":false,"error":"the thread's turn is running"}), "{th}");
        assert_eq!(rows(th).0, three("a", "b", "c"), "{th}: {e:?}"); assert_eq!(calls(th), vec![(call, format!("text {msg}"))], "asked once");
        assert!(e.is_empty(), "it never left the queue: {e:?}");
        // the agent takes it now: gone from the queue, given once more and no more
        refusals().lock().unwrap().remove(th); let (_, r) = ask(&h, "queue.steer", json!({"thread":th,"msg":msg})).await; assert_eq!(r, ok());
        assert_eq!(calls(th).len(), 2); assert!(!rows(th).0.iter().any(|x| x.0 == msg));
    }
    // nobody knows whether it has it: not put back, and said
    mk(&h, "rf4").await; queue(&h, "rf4", "a", "text a").await; refuse("rf4", crate::agents::UNSURE);
    let (e, r) = ask(&h, "queue.steer", json!({"thread":"rf4","msg":"a"})).await; assert_eq!((r["ok"].as_bool(), e.len()), (Some(false), 1), "{e:?}");
    assert!(r["error"].as_str().unwrap().contains("may or may not have it"), "{r}"); assert!(rows("rf4").0.is_empty());
    // Resume: the queue was never touched, and the hold is there again; not when nobody knows, and none is made where none was
    for (th, held, why, after) in [("rf5", true, "too many requests are waiting for this thread", "on"), ("rf6", true, crate::agents::UNSURE, ""), ("rf7", false, "too many requests are waiting for this thread", "")] {
        mk(&h, th).await; for m in ["a", "b", "c"] { queue(&h, th, m, &format!("text {m}")).await }
        if held { h.commit(&json!({"$":"SettingSet","key":format!("thread.config.hold.{th}"),"value":"on","at":9})).await.unwrap(); } refuse(th, why);
        let (e, r) = ask(&h, "queue.resume", json!({"thread":th})).await; assert_eq!(r["ok"], false, "{r}"); assert_eq!(rows(th), (three("a", "b", "c"), after.to_string()), "{th}: {e:?}");
        if why == crate::agents::UNSURE { assert!(r["error"].as_str().unwrap().contains("may or may not have them"), "{r}") } else { assert_eq!(r["error"], why) }
    }
}
// Retire.archive / Switch.go: AgentStop every time (an idle process too), a running turn interrupted first
#[tokio::test] async fn archive_delete_and_a_provider_switch_stop_the_agent_process() {
    let h = hub("stops").await;
    mk(&h, "s1").await; ask(&h, "thread.archive", json!({"thread":"s1"})).await; assert_eq!(calls("s1"), vec![("stop", String::new())]);
    mk(&h, "s5").await; h.commit(&json!({"$":"TurnChanged","thread":"s5","state":"running","at":9})).await.unwrap();
    ask(&h, "thread.delete", json!({"thread":"s5"})).await; assert_eq!(calls("s5"), vec![("interrupt", String::new()), ("stop", String::new())]);
    mk(&h, "s6").await; ask(&h, "thread.provider", json!({"thread":"s6","provider":"codex"})).await; assert_eq!(calls("s6"), vec![("stop", String::new())]);
    // a message waiting: Config.waits keeps the process (no AgentStop), as Switch.go
    mk(&h, "s7").await; queue(&h, "s7", "w", "waiting").await; ask(&h, "thread.provider", json!({"thread":"s7","provider":"codex"})).await; assert_eq!(calls("s7"), vec![]);
}

// archive_running_stops: archiving a running thread ends its turn (the agents module logs the interrupt) and its process goes; thread.delete also closes its page
struct Close(std::sync::Mutex<Vec<String>>);
impl crate::api::RpcHandler for Arc<Close> {
    fn methods(&self) -> &'static [&'static str] { &["browser.close"] }
    fn call<'a>(&'a self, _h: &'a Arc<Hub>, _w: &'a crate::api::Caller, id: &'a Value, _m: &'a str, p: &'a Value) -> crate::api::Fut<'a, Vec<Value>> {
        Box::pin(async move { self.0.lock().unwrap().push(p["thread"].as_str().unwrap_or("").into()); vec![json!({"t":"reply","id":id,"ok":true})] })
    }
}

// Going back to the agent whose session the thread still holds resumes that session: nothing to hand over when the other agent did nothing,
// and only what it did when it did (never Backplane's own "Now on ..." notes).
#[tokio::test] async fn switching_back_to_the_agent_that_holds_the_session_resumes_it_with_no_handoff() {
    let h = hub("back").await;
    say(&h, "t2", "user", "make a board", 1).await; say(&h, "t2", "assistant", "done", 2).await;
    h.commit(&json!({"$":"SessionSet","id":"t2","session":"S-claude","at":11})).await.unwrap();
    let (e, r) = ask(&h, "thread.provider", json!({"thread":"t2","provider":"codex"})).await; assert_eq!(r, ok());
    assert!(e.iter().any(|v| v["$"] == "TurnQueued"), "codex takes over and gets the conversation: {e:?}");
    let (e, r) = ask(&h, "thread.provider", json!({"thread":"t2","provider":"claude"})).await; assert_eq!(r, ok());
    assert!(!e.iter().any(|v| v["$"] == "TurnQueued"), "claude saw everything but the switch notes: no handoff: {e:?}");
    assert_eq!(e.iter().find(|v| v["$"] == "ActivityLogged").unwrap()["summary"], "Now on claude");
    let mut f = super::fold::Fold::default(); f.sync(&h.store).unwrap(); assert_eq!((f.threads["t2"].provider.as_str(), f.threads["t2"].session.as_str()), ("claude", "S-claude"), "its own session again");
    // codex works on it; back on claude, claude gets codex's work and no switch notes
    let (_, r) = ask(&h, "thread.provider", json!({"thread":"t2","provider":"codex"})).await; assert_eq!(r, ok());
    say(&h, "t2", "assistant", "codex wired the clock", 3).await;
    let (e, _) = ask(&h, "thread.provider", json!({"thread":"t2","provider":"claude"})).await;
    let text = e.iter().find(|v| v["$"] == "TurnQueued").expect("claude gets what codex did")["text"].as_str().unwrap().to_string();
    assert!(text.contains("Assistant: codex wired the clock") && !text.contains("Tool provider") && !text.contains("make a board"), "{text}");
}

// Home.start is atomic for the client: turn.start failing once leaves the thread, the retry delivers the message, a third try posts nothing
struct Starter(std::sync::Mutex<u32>, std::sync::Mutex<Vec<String>>);
impl crate::api::RpcHandler for Arc<Starter> {
    fn methods(&self) -> &'static [&'static str] { &["turn.start"] }
    fn call<'a>(&'a self, h: &'a Arc<Hub>, _w: &'a crate::api::Caller, id: &'a Value, _m: &'a str, p: &'a Value) -> crate::api::Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let n = { let mut c = self.0.lock().unwrap(); *c += 1; *c };
            if n == 1 { return vec![json!({"t":"reply","id":id,"ok":false,"error":"the agent is busy"})] }
            self.1.lock().unwrap().push(p["text"].as_str().unwrap_or("").into());
            h.commit(&json!({"$":"MessagePosted","thread":p["thread"],"msg":p["msg"],"role":"user","text":p["text"],"at":9})).await.unwrap();
            vec![json!({"t":"reply","id":id,"ok":true})]
        })
    }
}
#[tokio::test] async fn project_start_survives_a_failed_first_delivery() {
    let h = hub("homeatomic").await; let st = Arc::new(Starter(Default::default(), Default::default())); h.register_rpc(Arc::new(st.clone()));
    let p = json!({"project":"p1","msg":"hm9","text":"Make it"});
    let (e, r) = ask(&h, "project.start", p.clone()).await; assert_eq!(e[0]["$"], "ThreadCreated"); assert_eq!(r["ok"], false); assert_eq!(r["error"], "the agent is busy");
    let (e, r) = ask(&h, "project.start", p.clone()).await; assert!(e.iter().all(|v| v["$"] != "ThreadCreated"), "the thread is not made twice"); assert_eq!(r["ok"], true); assert_eq!(r["thread"], "home-hm9");
    assert_eq!(*st.1.lock().unwrap(), vec!["Make it".to_string()]);
    let (_, r) = ask(&h, "project.start", p).await; assert_eq!(r["ok"], true); assert_eq!(st.1.lock().unwrap().len(), 1, "a message that arrived is not posted again");
}

// thread.create with a creation key may name a base (a local branch that must exist) and a branch; no key: the params are ignored; a missing base refuses
#[tokio::test] async fn an_improvements_send_branches_from_the_named_local_base() {
    let h = hub("base").await; let repo = git_repo("base-repo");
    let g = |a: &[&str]| assert!(std::process::Command::new("git").args(a).current_dir(&repo).output().unwrap().status.success());
    g(&["branch", "gpui"]);
    h.commit(&json!({"$":"ProjectCreated","id":"pb","title":"r","root":repo.to_str().unwrap(),"at":9})).await.unwrap();
    let key = "0123456789abcdef0123456789abcdef";
    let (e, r) = ask(&h, "thread.create", json!({"project":"pb","creationKey":key,"base":"nope","branch":"x"})).await; assert!(e.is_empty(), "no thread for a missing base"); assert_eq!(r["error"], "base branch \"nope\" does not exist in this project");
    let (e, r) = ask(&h, "thread.create", json!({"project":"pb","creationKey":key,"base":"-x"})).await; assert!(e.is_empty()); assert!(r["error"].as_str().unwrap().contains("not a local branch name"));
    let (e, r) = ask(&h, "thread.create", json!({"project":"pb","creationKey":key,"base":"gpui","branch":"imp-ab12cd34"})).await; assert_eq!(r["ok"], true, "{r}"); assert_eq!(e[0]["$"], "ThreadCreated");
    // the job: branches from gpui, named imp-ab12cd34, under .backplane/worktrees
    let fold = Arc::new(tokio::sync::Mutex::new(super::fold::Fold::default()));
    let n0 = h.store.len();
    super::worktree::spawn_with(false, h.clone(), fold.clone(), "t77".into(), repo.to_str().unwrap().into(), "auto".into(), String::new(), "claude".into(), String::new(), super::worktree::Opts { base: "gpui".into(), branch: "imp-ab12cd34".into(), ..Default::default() });
    h.commit(&json!({"$":"ThreadCreated","id":"t77","project":"pb","title":"x","env":"worktree","branch":"","worktree":"","provider":"claude","model":"","at":9})).await.unwrap();
    let ev = settled(&h, n0 + 1, 2).await;
    let set = ev.iter().find(|v| v["$"] == "WorktreeSet").unwrap_or_else(|| panic!("{ev:?}"));
    assert_eq!(set["branch"], "imp-ab12cd34"); assert!(set["worktree"].as_str().unwrap().ends_with("/.backplane/worktrees/imp-ab12cd34"));
    // a base that vanished after the check: an error note, and NO WorktreeSkipped (the thread must not fall back to the project folder)
    let n1 = h.store.len();
    super::worktree::spawn_with(false, h.clone(), fold, "t78".into(), repo.to_str().unwrap().into(), "auto".into(), String::new(), "claude".into(), String::new(), super::worktree::Opts { base: "gone".into(), branch: "b2".into(), ..Default::default() });
    let ev = settled(&h, n1, 1).await; tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let ev2: Vec<Value> = h.store.range(n1, h.store.len()).unwrap().iter().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert!(ev.iter().chain(ev2.iter()).any(|v| v["$"] == "ActivityLogged" && v["tone"] == "error" && v["summary"].as_str().unwrap().contains("could not make the worktree from gone")));
    assert!(!ev2.iter().any(|v| v["$"] == "WorktreeSkipped"));
    // no creation key: base and branch are ignored (today's thread.create), and nothing is checked
    let (e, r) = ask(&h, "thread.create", json!({"project":"pb","base":"nope","branch":"x"})).await; assert_eq!(r["ok"], true); assert_eq!(e[0]["$"], "ThreadCreated");
}

async fn ask_on(h: &Arc<Hub>, c: &mut crate::hub::Conn, m: &str, p: Value) -> (Vec<Value>, Value) {
    let n0 = h.store.len(); let out = h.request(c, &json!({"id":7,"m":m,"p":p})).await;
    let ev = h.store.range(n0, h.store.len()).unwrap().iter().map(|l| { let mut v: Value = serde_json::from_str(l).unwrap(); if v.get("at").is_some() { v["at"] = json!(0) } v }).collect();
    (ev, out[0].clone())
}
#[tokio::test] async fn selecting_an_account_keeps_each_accounts_session_and_hands_over_what_it_missed() {
    use crate::settings::accounts as ac;
    let h = hub("acct-select").await;
    let inv = json!({"version":1,"revision":1,"profiles":[{"id":"w","provider":"claude","state":"connected","epoch":3,"label":"Work"},{"id":"d","provider":"claude","state":"disconnected","epoch":1,"label":"Old"}],"error":""}).to_string();
    h.commit(&json!({"$":"SettingSet","key":"accounts.inventory","value":inv,"at":1})).await.unwrap();
    h.commit(&json!({"$":"SettingSet","key":"account.thread.t1.claude","value":ac::binding_show("", 0),"at":1})).await.unwrap();
    h.commit(&json!({"$":"SessionSet","id":"t1","session":"sess-default","at":2})).await.unwrap();
    say(&h, "t1", "user", "make a board", 1).await; say(&h, "t1", "assistant", "done", 2).await;
    let sel = |profile: &str, epoch: u64, expected: String| json!({"thread":"t1","profile":profile,"epoch":epoch,"expected":expected});
    let (e, r) = ask(&h, "accounts.select", sel("w", 3, ac::binding_show("", 0))).await;
    assert_eq!(r["error"], ac::GATE, "only a client granted account access (e {e:?})");
    let (mut c, _) = h.connect(true); crate::settings::accounts_hub::grant_client(&c.gen, c.client);
    let (e, r) = ask_on(&h, &mut c, "accounts.select", sel("w", 3, ac::binding_show("w", 3))).await; assert_eq!(r["ok"], false, "a menu from before another selection: {e:?}");
    let (_, r) = ask_on(&h, &mut c, "accounts.select", sel("d", 1, ac::binding_show("", 0))).await; assert_eq!(r["error"], ac::unavailable(&ac::profile(&inv, "d"), 1), "a disconnected profile");
    let (_, r) = ask_on(&h, &mut c, "accounts.select", sel("w", 2, ac::binding_show("", 0))).await; assert_eq!(r["error"], ac::unavailable(&ac::profile(&inv, "w"), 2), "the sign-in changed");
    let (e, r) = ask_on(&h, &mut c, "accounts.select", sel("w", 3, ac::binding_show("", 0))).await; assert_eq!(r, ok());
    let set = |k: &str| e.iter().find(|v| v["$"] == "SettingSet" && v["key"] == k).map(|v| v["value"].clone());
    assert_eq!(set("account.thread.t1.claude"), Some(json!(ac::binding_show("w", 3))));
    assert_eq!(set(&ac::session_key("t1", "claude", "", 0)), Some(json!("sess-default")), "the old account's session is kept under its own key");
    assert_eq!(e.iter().find(|v| v["$"] == "SessionSet").unwrap()["session"], "", "the new account has no session yet: it starts fresh");
    assert!(e.iter().any(|v| v["$"] == "TurnQueued" && v["text"].as_str().unwrap().contains("Selected another account") && v["text"].as_str().unwrap().contains("make a board")), "it is handed what it missed: {e:?}");
    let back = json!({"thread":"hub|t1","profile":"","epoch":0,"expected":ac::binding_show("w", 3)});
    let (_, r) = ask_on(&h, &mut c, "accounts.select", back).await; assert_eq!(r, ok(), "the picture names a thread hub|id: it is the same thread");
    let (_, r) = ask_on(&h, &mut c, "accounts.select", sel("w", 3, ac::binding_show("", 0))).await; assert_eq!(r, ok());
    h.commit(&json!({"$":"TurnChanged","thread":"t1","state":"running","at":9})).await.unwrap();
    let (_, r) = ask_on(&h, &mut c, "accounts.select", sel("", 0, ac::binding_show("w", 3))).await; assert_eq!(r["error"], "Finish or stop the current turn before selecting another account.");
    crate::settings::accounts_hub::revoke_client(c.client);
}

#[tokio::test] async fn project_new_and_start_with_text_refuse_without_creating_folder_or_events_when_no_provider() {
    let h = hub("np-proj").await;
    let mut about = serde_json::Map::new();
    for (agent, _) in crate::present::keys::AGENTS {
        about.insert((*agent).to_string(), json!({"cli": ""}));
    }
    let _guard = crate::settings::provider_notice::override_for_test(&h, true, json!({"probed": true, "about": about}));
    let parent = crate::plat::tmp::dir("cmds-np-dir");
    let target = parent.join("fresh-proj");
    let (ev, r) = ask(&h, "project.new", json!({"path": target.to_string_lossy(), "empty": true, "text": "build it"})).await;
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["errorCode"], crate::settings::provider_notice::SEND_GUARD_CODE);
    assert_eq!(r["error"], crate::settings::provider_notice::SEND_GUARD_ERROR);
    assert!(ev.is_empty(), "refused project.new must log zero events: {ev:?}");
    assert!(!target.exists(), "refused project.new must create no folder on disk");

    let (ev2, r2) = ask(&h, "project.start", json!({"project": "p1", "msg": "start-1", "text": "hello"})).await;
    assert_eq!(r2["ok"], false, "{r2}");
    assert_eq!(r2["errorCode"], crate::settings::provider_notice::SEND_GUARD_CODE);
    assert!(ev2.is_empty(), "refused project.start must log zero events: {ev2:?}");
}

#[tokio::test] async fn mismatched_provider_and_model_are_sanitized_everywhere() {
    let h = hub("mismatch").await;
    // Persisted codex + opus (exact bug state) -> thread.create clears model to ""
    h.commit(&json!({"$":"SettingSet","key":"agent.provider","value":"codex","at":9})).await.unwrap();
    h.commit(&json!({"$":"SettingSet","key":"agent.model","value":"opus","at":9})).await.unwrap();
    let (e, r) = ask(&h, "thread.create", json!({"project":"p1"})).await;
    assert_eq!(r["ok"], true);
    assert_eq!(e[0]["provider"], "codex");
    assert_eq!(e[0]["model"], "", "persisted codex+opus must sanitize to default");

    // claude + opus default, explicit provider: "codex" -> must NOT inherit opus
    h.commit(&json!({"$":"SettingSet","key":"agent.provider","value":"claude","at":10})).await.unwrap();
    let (e, r) = ask(&h, "thread.create", json!({"project":"p1","provider":"codex"})).await;
    assert_eq!(r["ok"], true);
    assert_eq!(e[0]["provider"], "codex");
    assert_eq!(e[0]["model"], "", "explicit codex must not inherit claude agent.model");

    // Explicit thread.create {provider: "codex", model: "opus"} -> sanitized to ""
    let (e, r) = ask(&h, "thread.create", json!({"project":"p1","provider":"codex","model":"opus"})).await;
    assert_eq!(r["ok"], true);
    let th_codex = r["thread"].as_str().unwrap().to_string();
    assert_eq!(e[0]["provider"], "codex");
    assert_eq!(e[0]["model"], "", "explicit codex+opus sanitized");
    h.commit_many(&e).await.unwrap();

    // thread.modes with "opus" on a codex thread -> sanitized to ""
    let (e, r) = ask(&h, "thread.modes", json!({"thread": th_codex, "model": "opus"})).await;
    assert_eq!(r["ok"], true);
    assert_eq!(e[0]["model"], "", "thread.modes must sanitize opus on codex");

    // thread.provider switching to codex with model "opus" -> sanitized to ""
    let (e, r) = ask(&h, "thread.provider", json!({"thread": "t1", "provider": "codex", "model": "opus"})).await;
    assert_eq!(r["ok"], true);
    assert_eq!(e.iter().find(|x| x["$"] == "ProviderSet").unwrap()["model"], "", "thread.provider must sanitize opus on codex");

    // thread.fork on a persisted codex + opus thread -> fork gets model ""
    h.commit(&json!({"$":"ThreadCreated","id":"tbad","project":"p1","title":"Bad","env":"local","branch":"","worktree":"","provider":"codex","model":"opus","at":11})).await.unwrap();
    let (e, r) = ask(&h, "thread.fork", json!({"thread": "tbad"})).await;
    assert_eq!(r["ok"], true);
    assert_eq!(e[0]["provider"], "codex");
    assert_eq!(e[0]["model"], "", "fork of persisted codex+opus clears model");
}

// a new thread and the fetch before its worktree, against origins that are slow, silent or refuse
#[cfg(unix)] #[path = "fetch_tests.rs"] mod fetch;

#[tokio::test]
async fn onboarding_star_selects_the_login_for_new_threads_and_rejects_stale_picks() {
    use crate::settings::{accounts, accounts_hub, set};
    let h = hub("onboard-star").await;
    h.register_rpc(Arc::new(set::SettingSet));
    h.register_rpc(Arc::new(accounts::AccountsDefault));
    let (mut c, _) = h.connect(true);
    let inventory = json!({"profiles":[
        {"provider":"codex","id":"other","epoch":2,"state":"connected"},
        {"provider":"codex","id":"work","epoch":3,"state":"connected"}
    ]});
    for (key, value) in [("accounts.inventory", inventory.to_string()), ("agent.provider", "claude".into()), ("agent.model", "opus".into())] {
        h.commit(&json!({"$":"SettingSet","key":key,"value":value,"at":9})).await.unwrap();
    }
    let star = |epoch: u64| json!({"provider":"codex","profile":"work","epoch":epoch,"agentDefault":true});
    assert_eq!(ask_on(&h, &mut c, "accounts.default", star(3)).await.1["ok"], false);
    accounts_hub::grant_client(&c.gen, c.client);
    let (events, reply) = ask_on(&h, &mut c, "accounts.default", star(2)).await;
    assert_eq!(reply["ok"], false);
    assert!(events.is_empty(), "a stale pick must not change either default");
    assert_eq!(ask_on(&h, &mut c, "accounts.default", star(3)).await.1, ok());
    accounts_hub::revoke_client(c.client);
    assert_eq!(h.setting("agent.model").await, None);
    let (events, reply) = ask(&h, "thread.create", json!({"project":"p1"})).await;
    assert_eq!(events[0]["provider"], "codex");
    assert_eq!(events[1]["key"], accounts::binding_key(reply["thread"].as_str().unwrap(), "codex"));
    assert_eq!(events[1]["value"], accounts::binding_show("work", 3));
}

/// Agents of which one does not stop until it is let go.
struct Slow { asked: tokio::sync::Notify, go: tokio::sync::Notify }
impl super::seam::Seam for Slow {
    fn stop<'a>(&'a self, _: &'a str) -> crate::api::Fut<'a, ()> { Box::pin(async move { self.asked.notify_one(); self.go.notified().await }) }
    fn interrupt<'a>(&'a self, _: &'a str) -> crate::api::Fut<'a, ()> { Box::pin(async {}) }
    fn start_queued<'a>(&'a self, _: &'a str, _: &'a str) -> crate::api::Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
    fn steer<'a>(&'a self, _: &'a str, _: &'a str, _: Vec<Value>) -> crate::api::Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
    fn start_one<'a>(&'a self, _: &'a str, _: &'a str, _: Vec<Value>) -> crate::api::Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
}
#[tokio::test] async fn an_agent_slow_to_stop_holds_up_its_own_thread_only() {
    use crate::api::{Caller, RpcHandler}; const LONG: std::time::Duration = std::time::Duration::from_secs(20);
    let h = hub("slowstop").await; for p in ["p2", "p3"] { h.commit(&json!({"$":"ProjectCreated","id":p,"title":p,"root":format!("/work/{p}"),"at":6})).await.unwrap(); }
    h.commit(&json!({"$":"ThreadCreated","id":"c1","project":"chats","title":"x","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":6})).await.unwrap();
    let slow = Arc::new(Slow { asked: Default::default(), go: Default::default() });
    let c = Arc::new(super::Commands { fold: Arc::new(tokio::sync::Mutex::new(Default::default())), seam: Some(slow.clone()), turns: Default::default(), giving: Default::default() });
    let run = |m: &'static str, p: Value| { let (c, hub) = (c.clone(), h.hub.clone()); tokio::spawn(async move { c.call(&hub, &Caller { gen: String::new(), client: 0 }, &json!(1), m, &p).await[0].clone() }) };
    // its project goes while the agent stops: the move sees it
    let first = run("thread.move_project", json!({"thread":"c1","project":"p2"})); slow.asked.notified().await;
    let r = tokio::time::timeout(LONG, run("project.remove", json!({"project":"p2"}))).await.expect("another command does not wait").unwrap(); assert_eq!(r["ok"], true, "{r}");
    slow.go.notify_one(); let r = first.await.unwrap(); assert_eq!(r["ok"], false, "{r}");
    // a thread is made meanwhile, and the same thread's own request comes after
    let first = run("thread.move_project", json!({"thread":"c1","project":"p3"})); slow.asked.notified().await;
    let own = run("thread.rename", json!({"thread":"c1","title":"Later"}));
    for t in ["a", "b"] { let r = tokio::time::timeout(LONG, run("thread.create", json!({"project":"p1","title":t}))).await.expect("nor does this one").unwrap(); assert_eq!(r["ok"], true, "{r}") }
    assert!(!own.is_finished()); slow.go.notify_one(); assert_eq!(first.await.unwrap()["ok"], true); assert_eq!(own.await.unwrap()["ok"], true);
    let log: Vec<Value> = h.store.range(0, h.store.len()).unwrap().iter().map(|l| serde_json::from_str(l).unwrap()).collect();
    let at = |f: &dyn Fn(&Value) -> bool| log.iter().position(|v| f(v)).unwrap();
    let moved = at(&|v| v["summary"] == "Moved to p3"); assert!(moved < at(&|v| v["$"] == "ThreadRenamed" && v["title"] == "Later"), "the thread's own requests keep their order");
    // each request its own numbers: the move's is past those given while it waited
    let n = |s: &Value| s.as_str().unwrap().rsplit('-').next().unwrap().parse::<u64>().unwrap(); let made: Vec<u64> = log.iter().filter(|v| v["$"] == "ThreadCreated" && ["a", "b"].contains(&v["title"].as_str().unwrap())).map(|v| n(&v["id"])).collect();
    assert_eq!(made.len(), 2); assert!(made.iter().all(|m| n(&log[moved]["act"]) > *m), "{made:?} {}", log[moved]);
}

/// To-dos added within one second are told apart: a move or a delete is of one of them.
#[tokio::test] async fn todos_added_in_one_second_have_ids_of_their_own() {
    let h = hub("todoids").await; let mut ids = std::collections::HashSet::new();
    for i in 0..6 { let (e, r) = ask(&h, "todos.edit", json!({"thread":"t1","op":"add","text":format!("item {i}")})).await; assert_eq!(r, ok());
        let d: Value = serde_json::from_str(e[0]["data"].as_str().unwrap()).unwrap(); ids.insert(d["id"].as_str().unwrap().to_string()); }
    assert_eq!(ids.len(), 6, "{ids:?}");
}

// A mode tightened while a turn runs: the thread says when it applies. Loosened, unchanged, or with no turn running: no word
#[tokio::test] async fn a_mode_tightened_during_a_turn_says_when_it_applies() {
    let h = hub("tighter").await; mk(&h, "md1").await;
    let said = |e: &[Value]| e.iter().filter(|x| x["$"] == "ActivityLogged" && x["kind"] == "mode").map(|x| (x["thread"].as_str().unwrap().to_string(), x["summary"].as_str().unwrap().to_string())).collect::<Vec<_>>();
    let set = |r: &str| json!({"thread":"md1","runtime":r}); let one = vec![("md1".to_string(), "Applies from the next turn. Stop this turn to apply it now.".to_string())];
    let (e, r) = ask(&h, "thread.modes", set("approval-required")).await; assert_eq!(r, ok()); assert!(said(&e).is_empty(), "no turn runs: {e:?}"); ask(&h, "thread.modes", set("full-access")).await;
    h.commit(&json!({"$":"TurnChanged","thread":"md1","state":"running","at":9})).await.unwrap();
    for (to, says) in [("auto", true), ("auto", false), ("auto-accept-edits", true), ("approval-required", true), ("auto-accept-edits", false), ("full-access", false), ("approval-required", true)] {
        let (e, r) = ask(&h, "thread.modes", set(to)).await; assert_eq!(r, ok()); assert_eq!(e[0]["runtime"], to); assert_eq!(said(&e), if says { one.clone() } else { vec![] }, "{to}: {e:?}");
    }
    let (e, _) = ask(&h, "thread.modes", json!({"thread":"md1","interaction":"plan"})).await; assert_eq!(said(&e), one, "plan mode changes nothing");
    let (e, _) = ask(&h, "thread.modes", json!({"thread":"md1","interaction":"default"})).await; assert!(said(&e).is_empty());
    let (e, _) = ask(&h, "thread.modes", json!({"thread":"md1","model":"sonnet"})).await; assert!(said(&e).is_empty(), "another model is no mode");
}

#[tokio::test]
async fn r152_move_refuses_missing_target_without_changing_the_project() {
    let h = hub("move-missing").await;
    let d = crate::plat::tmp::dir("move-empty");
    let (events, reply) = ask(&h, "project.move", json!({"project":"p1","path":d.join("missing")})).await;
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(reply["error"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(!events.iter().any(|e| e["$"] == "ProjectCreated" || e["$"] == "WorktreeSet"));
}

#[tokio::test]
async fn r152_move_repairs_a_link_and_names_only_the_unrepaired_thread() {
    let h = hub("move-links").await;
    let d = crate::plat::tmp::dir("move-links");
    let old = d.join("before");
    let new = d.join("after");
    std::fs::create_dir(&old).unwrap();
    let git = |root: &std::path::Path, args: &[&str]| {
        let r = std::process::Command::new("git").current_dir(root)
            .args(["-c","user.name=Test","-c","user.email=test@example.com","-c","commit.gpgsign=false"]).args(args).output().unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    };
    git(&old, &["init","-q"]);
    git(&old, &["commit","--allow-empty","-qm","first"]);
    git(&old, &["worktree","add","--detach",".backplane/worktrees/w2"]);
    let shown = |p: &std::path::Path| p.to_string_lossy().replace('\\',"/");
    h.commit_many(&[
        json!({"$":"ProjectCreated","id":"p1","title":"P","root":shown(&old),"at":5}),
        json!({"$":"WorktreeSet","id":"t2","branch":"","worktree":shown(&old.join(".backplane/worktrees/w2")),"at":6}),
        json!({"$":"WorktreeSet","id":"t1","branch":"","worktree":shown(&old.join(".backplane/worktrees/lost")),"at":7}),
    ]).await.unwrap();
    std::fs::rename(&old,&new).unwrap();
    let (_, reply) = ask(&h,"project.move",json!({"project":"p1","path":shown(&new)})).await;
    assert_eq!(reply["ok"],true,"{reply}");
    assert_eq!(reply["result"]["unrepaired"],json!(["t1"]),"{reply}");
    git(&new.join(".backplane/worktrees/w2"), &["rev-parse","--verify","HEAD"]);
    let calls = crate::files::git::started(&shown(&new));
    assert_eq!(calls.iter().filter(|a| a.iter().any(|x| x=="repair")).count(), 1);
    std::fs::rename(&new,&old).unwrap();
    let (_, back) = ask(&h,"project.move",json!({"project":"p1","path":shown(&old)})).await;
    assert_eq!(back["ok"],true,"{back}");
    assert_eq!(back["result"]["unrepaired"],json!(["t1"]),"{back}");
    git(&old.join(".backplane/worktrees/w2"), &["rev-parse","--verify","HEAD"]);
    std::fs::remove_dir_all(old.join(".git/worktrees/w2")).unwrap();
    let from = h.store.len();
    for _ in 0..2 { crate::files::history_guard::check(&h, "t2", None).await.unwrap(); }
    assert_eq!(h.store.range(from, usize::MAX).unwrap().iter().filter(|l| l.contains("worktree link for")).count(), 1);
}

#[tokio::test]
async fn r152_move_without_history_requires_the_same_choice_again() {
    let h = hub("move-confirm").await;
    let a = crate::plat::tmp::dir("move-a");
    let b = crate::plat::tmp::dir("move-b");
    h.commit(&crate::files::history_guard::setting("git.history.p1", &"1".repeat(40))).await.unwrap();
    for d in [&a,&b,&a] {
        let (ev, reply) = ask(&h,"project.move",json!({"project":"p1","path":d.path()})).await;
        assert_eq!(reply["ok"],false,"{reply}");
        assert!(reply["error"].as_str().unwrap().contains("five minutes"));
        assert!(ev.is_empty());
    }
    let (_, reply) = ask(&h,"project.move",json!({"project":"p1","path":a.path()})).await;
    assert_eq!(reply["ok"],true,"{reply}");
    assert!(h.setting("git.history.p1").await.unwrap_or_default().is_empty());
}

#[tokio::test]
async fn r153_running_turn_keeps_its_folder() {
    let h = hub("moving-running").await;
    let dir = crate::plat::tmp::dir("other-root");
    let p = json!({"project":"p1","path":dir.path()});
    h.commit(&json!({"$":"TurnChanged","thread":"t2","state":"running","at":6})).await.unwrap();
    let (events, reply) = ask(&h, "project.move", p.clone()).await;
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(reply["error"].as_str().unwrap().contains("turn"));
    assert!(events.is_empty());
    h.commit(&json!({"$":"TurnChanged","thread":"t2","state":"completed","at":7})).await.unwrap();
    assert_eq!(ask(&h, "project.move", p).await.1["ok"], true);
}
