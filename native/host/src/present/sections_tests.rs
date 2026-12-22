//! D11 and D12 (docs/ALWAYS-ON.md section 8): every state the hub has a thread in, and where the sidebar puts it.
use super::*;
use crate::present::merged::{merged_projects, RegMachine, RegProject, RegThread};
use serde_json::json;

const NOW: u64 = 10_000_000;
fn st(evs: &[Value]) -> State { let mut s = State::new(); s.lean = true; for e in evs { assert!(s.apply(e), "{e}"); } s }
fn pc(id: &str, title: &str, root: &str, at: u64) -> Value { json!({"$":"ProjectCreated","id":id,"title":title,"root":root,"at":at}) }
fn tc(id: &str, p: &str, at: u64) -> Value { json!({"$":"ThreadCreated","id":id,"project":p,"title":format!("T {id}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":at}) }
fn turn(id: &str, state: &str, at: u64) -> Value { json!({"$":"TurnChanged","thread":id,"state":state,"at":at}) }
fn set(k: &str, v: &str, at: u64) -> Value { json!({"$":"SettingSet","key":k,"value":v,"at":at}) }
fn ask(id: &str, th: &str, kind: &str) -> Value { json!({"$":"AskOpened","id":id,"thread":th,"kind":kind,"tool":"Bash","detail":"rm x","options":""}) }
/// one project with one thread, then `evs`
fn one(evs: &[Value]) -> State { let mut v = vec![pc("p1", "Proj", "/nowhere/proj", NOW - 100), tc("t1", "p1", NOW - 90)]; v.extend(evs.iter().cloned()); st(&v) }

// ---- the status words ------------------------------------------------------------------------------------------------------
#[test] fn every_turn_state_has_its_word() {
    assert_eq!(status(&one(&[]), "t1"), "idle");
    assert_eq!(status(&one(&[turn("t1", "running", NOW - 50)]), "t1"), "running");
    assert_eq!(status(&one(&[turn("t1", "completed", NOW - 50)]), "t1"), "done");
    assert_eq!(status(&one(&[turn("t1", "failed", NOW - 50)]), "t1"), "failed");
    assert_eq!(status(&one(&[turn("t1", "interrupted", NOW - 50)]), "t1"), "interrupted");
    assert_eq!(status(&one(&[]), "nope"), "idle", "an unknown thread");
}
#[test] fn every_ask_is_needs_and_comes_before_the_turn() {
    for k in ["approval", "input", "plan", "browser", "question"] { assert_eq!(status(&one(&[turn("t1", "running", NOW - 50), ask("q1", "t1", k)]), "t1"), "needs", "{k}"); }
    assert_eq!(status(&one(&[json!({"$":"PendingChanged","thread":"t1","count":1,"at":NOW-40})]), "t1"), "needs", "a permission pending");
    assert_eq!(status(&one(&[turn("t1", "failed", NOW - 50), set("auth.wait.t1", "claude", NOW - 40)]), "t1"), "needs", "a sign-in it waits on");
    assert_eq!(status(&one(&[set("secret.ask.boat.api_key", &json!({"thread":"t1","purpose":"x"}).to_string(), NOW - 40)]), "t1"), "needs", "a secret it asked for");
    assert_eq!(status(&one(&[ask("q1", "t1", "approval"), json!({"$":"AskClosed","id":"q1","answer":"yes"})]), "t1"), "idle", "an answered ask is gone");
}
#[test] fn the_phases_after_a_turn_are_monitoring() {
    let bg = "b1\twatching shell\t\t\tshell";
    assert_eq!(status(&one(&[turn("t1", "completed", NOW - 50), set("bg.t1", bg, NOW - 40)]), "t1"), "monitoring", "a background shell");
    assert_eq!(status(&one(&[turn("t1", "completed", NOW - 50), set("bg.t1", "b1\t\u{1}ended:0\t\t\tshell", NOW - 40)]), "t1"), "done", "an ended one is not");
    assert_eq!(status(&one(&[turn("t1", "completed", NOW - 50), set("watch.t1", "w1\twatching pr", NOW - 40)]), "t1"), "monitoring", "a watch");
    assert_eq!(status(&one(&[tc("t2", "p1", NOW - 80), turn("t1", "completed", NOW - 50), json!({"$":"TaskDelegated","task":"k1","parent":"t1","child":"t2","depth":1,"at":NOW-45})]), "t1"), "monitoring", "a delegated task");
    assert_eq!(status(&one(&[turn("t1", "completed", NOW - 50), set("order.wait.t1", "o1", NOW - 40)]), "t1"), "monitoring", "an order it waits on");
}
#[test] fn a_usage_limit_and_a_restart_cut_have_their_own_words() {
    assert_eq!(status(&one(&[turn("t1", "interrupted", NOW - 50), json!({"$":"TurnQueued","thread":"t1","msg":"fallback:held:1","text":"go on"})]), "t1"), "limit", "held in line for the reset");
    assert_eq!(status(&one(&[turn("t1", "failed", NOW - 50), set("provider.resume.t1", &json!({"reset":NOW+60}).to_string(), NOW - 40)]), "t1"), "limit", "a resume record");
    assert_eq!(status(&one(&[turn("t1", "running", NOW - 60), turn("t1", "interrupted", NOW - 50), set("sidebar.cut.t1", &(NOW - 50).to_string(), NOW - 50)]), "t1"), "cut");
    assert_eq!(status(&one(&[turn("t1", "completed", NOW - 60), json!({"$":"TurnQueued","thread":"t1","msg":"m9","text":"next"})]), "t1"), "done", "a queued message nothing took is not running work");
    assert_eq!(status(&one(&[turn("t1", "interrupted", NOW - 60), json!({"$":"TurnQueued","thread":"t1","msg":"m9","text":"next"})]), "t1"), "interrupted", "nor does it hide a stop");
}
#[test] fn a_turn_that_starts_clears_the_cut_mark() {
    let s = one(&[turn("t1", "interrupted", NOW - 50), set("sidebar.cut.t1", "1", NOW - 50)]);
    let ev = meta(&s, &turn("t1", "running", NOW - 10));
    assert_eq!(ev, vec![set("sidebar.cut.t1", "", NOW - 10)]);
    assert!(meta(&s, &turn("t1", "completed", NOW - 10)).is_empty() && meta(&one(&[]), &turn("t1", "running", NOW)).is_empty());
}

// ---- D11: visible or hidden ------------------------------------------------------------------------------------------------
#[test] fn running_needs_and_monitoring_always_show_and_finished_or_idle_never_do() {
    assert!(visible(&one(&[turn("t1", "running", NOW - 50)]), "t1"));
    assert!(visible(&one(&[ask("q1", "t1", "approval")]), "t1"));
    assert!(visible(&one(&[turn("t1", "completed", NOW - 50), set("bg.t1", "b1\twatching\t\t\tshell", NOW - 40)]), "t1"));
    assert!(visible(&one(&[turn("t1", "interrupted", NOW - 50), json!({"$":"TurnQueued","thread":"t1","msg":"fallback:held:1","text":"x"})]), "t1"), "limit-held");
    assert!(!visible(&one(&[turn("t1", "completed", NOW - 50)]), "t1"), "done");
    assert!(!visible(&one(&[]), "t1"), "idle");
}
#[test] fn a_thread_that_needs_the_person_is_never_hidden() {
    // settled, archived, snoozed, a mail run's thread: an open ask still shows
    let base = [ask("q1", "t1", "question")];
    let mut cases = vec![
        one(&[json!({"$":"ThreadSettled","id":"t1","manual":true,"at":NOW-30}), base[0].clone()]),
        one(&[json!({"$":"ThreadArchived","id":"t1","archived":true,"at":NOW-30}), base[0].clone()]),
        one(&[json!({"$":"ThreadSnoozed","id":"t1","until":NOW+9999,"at":NOW-30}), base[0].clone()]),
        one(&[set("sidebar.looked.t1", &NOW.to_string(), NOW), base[0].clone()]),
    ];
    cases.push(one(&[json!({"$":"PendingChanged","thread":"t1","count":2,"at":NOW-40}), json!({"$":"ThreadArchived","id":"t1","archived":true,"at":NOW-30})]));
    for (i, s) in cases.iter().enumerate() { assert!(visible(s, "t1"), "case {i}"); assert_eq!(status(s, "t1"), "needs", "case {i}"); }
    // and it is in Needs you, archived or not
    for s in &cases { let rows = merged_projects(s, &[], &|_| false, &|_| String::new(), "desk", &[]); let v = build(s, &rows, &Value::Null, &ctx(&HashSet::new())); assert_eq!(census(&v).get("needs"), Some(&1), "{v}"); }
}
#[test] fn an_abnormal_stop_shows_until_the_person_looks_at_it_or_settles_it() {
    for (w, evs) in [("failed", vec![turn("t1", "failed", NOW - 50)]), ("interrupted", vec![turn("t1", "interrupted", NOW - 50)]),
                     ("cut", vec![turn("t1", "interrupted", NOW - 50), set("sidebar.cut.t1", "1", NOW - 50)])] {
        let s = one(&evs); assert_eq!(status(&s, "t1"), w); assert!(visible(&s, "t1"), "{w} shows");
        // the person opens it: the look mark (written once), and it is hidden
        let ev = look(&s, "t1", NOW); assert_eq!(ev.len(), 1, "{w}");
        let mut e2 = evs.clone(); e2.extend(ev.clone()); let looked = one(&e2);
        assert!(!visible(&looked, "t1"), "{w}: looked at"); assert!(look(&looked, "t1", NOW + 5).is_empty(), "{w}: marked once");
        // something new after the look (a second failure, a restart's cut) shows it again
        let mut e3 = e2.clone(); e3.push(turn("t1", "failed", NOW + 50)); assert!(visible(&one(&e3), "t1"), "{w}: moved again");
        // settled by hand
        let mut e4 = evs.clone(); e4.push(json!({"$":"ThreadSettled","id":"t1","manual":true,"at":NOW-20})); assert!(!visible(&one(&e4), "t1"), "{w}: settled");
    }
    assert!(look(&one(&[turn("t1", "completed", NOW - 50)]), "t1", NOW).is_empty(), "a finished thread needs no look mark");
    assert!(look(&one(&[turn("t1", "running", NOW - 50)]), "t1", NOW).is_empty());
}
#[test] fn a_pinned_thread_always_shows_and_a_deleted_or_mail_run_never() {
    let s = one(&[turn("t1", "completed", NOW - 50), json!({"$":"ThreadPinned","id":"t1","pinned":true,"at":NOW-40})]);
    assert!(visible(&s, "t1"));
    assert!(!visible(&one(&[json!({"$":"ThreadDeleted","id":"t1","at":NOW-40})]), "t1"));
}
/// A pinned thread is a fixed row of its project: first under it, in the order pinned, whatever runs below, and never cut by the row cap.
#[test] fn a_pinned_thread_is_first_under_its_project_and_every_row_of_this_machine_has_its_menu() {
    let pin = |id: &str, on: bool, at: u64| json!({"$":"ThreadPinned","id":id,"pinned":on,"at":at});
    let mut evs = vec![tc("t2", "p1", NOW - 80), tc("t3", "p1", NOW - 70), turn("t1", "completed", NOW - 60), turn("t3", "completed", NOW - 55), turn("t2", "running", NOW - 10), pin("t3", true, NOW - 40), pin("t1", true, NOW - 30)];
    let under = |s: &State| { let rows = merged_projects(s, &[], &|_| false, &|_| String::new(), "desk", &[]); let v = build(s, &rows, &Value::Null, &ctx(&HashSet::new())); sec(&v, "active")["rows"][0]["threads"].clone() };
    let names = |u: &Value| u.as_array().unwrap().iter().map(|r| r["title"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let u = under(&one(&evs));
    assert_eq!(names(&u), ["T t3", "T t1"], "the pins first, as pinned; the running one is a row of Running");
    let running = { let s = one(&evs); let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]); sec(&build(&s, &rows, &Value::Null, &ctx(&HashSet::new())), "running")["rows"].clone() };
    assert_eq!(names(&running), ["T t2"]); assert_eq!(running[0]["project"], "Proj"); assert_eq!(running[0]["settle"], "", "a thread that runs is not settled from under its turn");
    assert_eq!(u[0]["settle"], "h|t3", "a finished one settles in one press");
    let menu = |r: &Value| r["menu"].as_array().unwrap().iter().map(|m| (m["id"].as_str().unwrap().to_string(), m["action"].as_str().unwrap().to_string(), m["value"].as_str().unwrap().to_string())).collect::<Vec<_>>();
    assert_eq!(menu(&u[0]), [("unpin".into(), "row-unpin".into(), "h|t3".into()), ("settle".into(), "row-settle".into(), "h|t3".into())], "no Archive: it is Settle");
    assert_eq!(menu(&running[0])[0].0, "pin"); assert_eq!(u[0]["menu"][0]["label"], "Unpin"); assert_eq!(running[0]["menu"][0]["label"], "Pin");
    // its few fixed rows (two pins, one other) fold away under its chevron as every list of the sidebar does (2026-12-03)
    { let s = one(&evs); let key = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[])[0].key.clone();
      let mut f = evs.clone(); f.push(json!({"$":"SettingSet","key":format!("sidebar.fold.{key}"),"value":"1","at":NOW-1}));
      let s = one(&f); let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]); let v = build(&s, &rows, &Value::Null, &ctx(&HashSet::new()));
      let p = &sec(&v, "active")["rows"][0]; assert_eq!((p["fold"].as_str(), p["folded"].as_bool(), p["under"].as_u64()), (Some("project-fold"), Some(true), Some(2))); assert!(names(&p["threads"]).is_empty(), "folded: nothing under it"); }
    // ten more running threads, all newer: still the two pins alone (what runs is in Running)
    for i in 0..10 { let id = format!("r{i}"); evs.push(tc(&id, "p1", NOW - 9)); evs.push(turn(&id, "running", NOW - 5)); }
    let u = under(&one(&evs)); assert_eq!(names(&u), ["T t3", "T t1"]);
    // settled by hand, a thread gives up its pin (the state's law) and leaves; unpinned and done, the other leaves too. The page's Done row offers Pin and Unsettle
    evs.truncate(7); evs.push(json!({"$":"ThreadSettled","id":"t3","manual":true,"at":NOW-20})); evs.push(pin("t1", false, NOW - 20));
    let s = one(&evs); assert!(names(&under(&s)).is_empty());
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]); let open = HashSet::new();
    let pg = page(&s, &rows, &rows[0].key, &ctx(&open), true); let done = pg["sections"].as_array().unwrap().iter().find(|x| x["id"] == "done").unwrap();
    let t3 = done["rows"].as_array().unwrap().iter().find(|r| r["title"] == "T t3").unwrap(); assert_eq!((t3["menu"][0]["id"].as_str(), t3["menu"][1]["id"].as_str()), (Some("pin"), Some("unsettle")));
}
#[test] fn a_registry_row_shows_by_its_word() {
    for w in ["needs", "running", "limit", "monitoring", "failed", "cut", "interrupted"] { assert!(visible_word(w, false), "{w}"); }
    for w in ["done", "idle"] { assert!(!visible_word(w, false), "{w}"); assert!(visible_word(w, true), "{w} pinned"); }
}

// ---- D12: the sections ------------------------------------------------------------------------------------------------------
fn ctx(open: &HashSet<String>) -> Ctx<'_> { Ctx { hub: "h", now: NOW, query: "", open, selected: "" } }
fn ids(v: &Value) -> Vec<String> { v.as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap().to_string()).collect() }
fn titles(s: &Value) -> Vec<String> { s["rows"].as_array().unwrap().iter().map(|r| r["title"].as_str().unwrap_or("").to_string()).collect() }
fn sec<'a>(v: &'a Value, id: &str) -> &'a Value { v.as_array().unwrap().iter().find(|s| s["id"] == id).unwrap_or(&Value::Null) }
const DAY: u64 = 86400;
/// live (a running thread, old project), recent (activity yesterday), grouped (8 days), quiet (30 days), a failure elsewhere
fn world() -> State {
    st(&[pc("pa", "Alive", "/w/acme/alive", NOW - 90 * DAY), tc("ta", "pa", NOW - 90 * DAY), turn("ta", "running", NOW - 60),
         pc("pr", "Recent", "/w/acme/recent", NOW - 2 * DAY), tc("tr", "pr", NOW - DAY), turn("tr", "completed", NOW - DAY),
         pc("pg", "Grouped", "/w/acme/grouped", NOW - 9 * DAY), tc("tg", "pg", NOW - 8 * DAY), turn("tg", "completed", NOW - 8 * DAY),
         pc("pq", "Quiet one", "/w/other/quiet", NOW - 40 * DAY), tc("tq", "pq", NOW - 30 * DAY), turn("tq", "completed", NOW - 30 * DAY),
         pc("pf", "Failing", "/w/other/failing", NOW - 50 * DAY), tc("tf", "pf", NOW - 20 * DAY), turn("tf", "failed", NOW - 20 * DAY),
         ask("q1", "ta", "approval"), set(GROUPS, "on", NOW - 90 * DAY)])
}
/// Groups are a setting, off by default: the projects that are neither active nor quiet stay in the one list, newest first, no group is named,
/// and a group the person made is still a section (with a way back out of it).
#[test] fn automatic_groups_are_off_unless_the_setting_is_on() {
    let mut s = world(); s.apply(&set(GROUPS, "", NOW)); let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    assert!(!groups_on(&s) && groups_on(&world()));
    let v = build(&s, &rows, &Value::Null, &ctx(&HashSet::new()));
    assert_eq!(ids(&v), ["needs", "recent", "active", "quiet"], "no group section and no Idle in Focus");
    assert_eq!((v[0]["tab"].as_str(), v[2]["tab"].as_str()), (Some("focus"), Some("projects")));
    assert_eq!(titles(sec(&v, "active")), ["Alive", "Failing", "Grouped", "Recent"], "the grouped one is in the list, by name like the rest");
    assert!(groups_due(&s, &rows).is_empty(), "nothing asks Haiku for a name");
    let g = sec(&v, "active")["rows"].as_array().unwrap().iter().find(|r| r["title"] == "Grouped").unwrap().clone(); assert_eq!(g["group"], "");
    let sub = |r: &Value| r["menu"].as_array().unwrap().iter().find(|i| i["id"] == "move").unwrap()["sub"].as_array().unwrap().iter().map(|i| i["label"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(sub(&g), ["New group\u{2026}"]);
    // the person makes a group: it is a section, and the project's menu has the way back out
    let key = rows.iter().find(|p| p.name == "Grouped").unwrap().key.clone();
    for (k, val) in new_group_sets(&key, "Clients").unwrap() { s.apply(&set(&k, &val, NOW)); }
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let open: HashSet<String> = ["sec:group:custom:clients".to_string()].into(); let v = build(&s, &rows, &Value::Null, &ctx(&open));
    assert_eq!(ids(&v), ["needs", "recent", "active", "group:custom:clients", "quiet"]); assert_eq!(titles(sec(&v, "group:custom:clients")), ["Grouped"]);
    let g = sec(&v, "group:custom:clients")["rows"][0].clone(); assert_eq!(sub(&g), ["No group", "New group\u{2026}"]);
    let back = g["menu"].as_array().unwrap().iter().find(|i| i["id"] == "move").unwrap()["sub"][0]["value"].as_str().unwrap().to_string();
    assert_eq!(act(&s, &rows, "group-move", &back, &json!({}), NOW).unwrap().sets, vec![(format!("sidebar.group.of.{key}"), String::new())]);
}
#[test] fn the_sections_come_in_their_order_and_each_project_lands_once() {
    let s = world(); let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let bub = json!({"id":"h|bub","name":"Bub","uber":true});
    let open = HashSet::new(); let v = build(&s, &rows, &bub, &ctx(&open));
    assert_eq!(ids(&v), ["bub", "needs", "recent", "active", "group:folder:/w/acme", "quiet"]);
    // Needs you: the approval, then the failure (twenty days old, never looked at)
    assert_eq!(titles(sec(&v, "needs")), ["T ta", "T tf"]);
    assert_eq!(sec(&v, "needs")["rows"][0]["want"], "approval"); assert_eq!(sec(&v, "needs")["rows"][1]["want"], "failed");
    // Recent: a project with a visible thread (Alive runs, Failing's failure shows) or activity within three days; on the bench by name
    assert_eq!(titles(sec(&v, "active")), ["Alive", "Failing", "Recent"], "{v}");
    let alive = &sec(&v, "active")["rows"][0]; assert_eq!(alive["running"], 1); assert_eq!(alive["needsCount"], 1);
    assert!(alive["threads"].as_array().unwrap().is_empty(), "its thread is in Needs you, not repeated under it");
    // a group folds by default with its count, and Quiet too
    let g = sec(&v, "group:folder:/w/acme"); assert_eq!((g["open"].as_bool(), g["count"].as_u64(), g["rows"].as_array().unwrap().len()), (Some(false), Some(1), 0));
    assert_eq!(g["title"], "acme"); assert_eq!(sec(&v, "quiet")["count"], 1);
    // opened, they list their projects
    let open: HashSet<String> = ["sec:group:folder:/w/acme".to_string(), "sec:quiet".to_string()].into(); let v = build(&s, &rows, &bub, &ctx(&open));
    assert_eq!(titles(sec(&v, "group:folder:/w/acme")), ["Grouped"]); assert_eq!(titles(sec(&v, "quiet")), ["Quiet one"]);
}
#[test] fn a_long_done_list_keeps_the_rest_behind_older() {
    let mut evs = vec![]; for i in 2..=70 { let id = format!("t{i}"); evs.push(tc(&id, "p1", NOW - 5000 + i)); evs.push(turn(&id, "completed", NOW - 4000 + i)); }
    let s = one(&evs); let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]); let key = rows[0].key.clone();
    let lens = |v: &Value| -> Vec<(String, u64, usize)> { v["sections"].as_array().unwrap().iter().filter(|x| x["fold"] == true).map(|x| (x["title"].as_str().unwrap().to_string(), x["count"].as_u64().unwrap(), x["rows"].as_array().unwrap().len())).collect() };
    let none = HashSet::new(); let older: HashSet<String> = ["page-older".to_string()].into();
    assert_eq!(lens(&page(&s, &rows, &key, &ctx(&none), false)), [("Done (69)".to_string(), 69, 0), ("Older (9)".to_string(), 0, 0)], "Done folded: no Older head");
    assert_eq!(lens(&page(&s, &rows, &key, &ctx(&none), true)), [("Done (69)".to_string(), 69, 60), ("Older (9)".to_string(), 9, 0)], "the newest 60, the rest counted");
    assert_eq!(lens(&page(&s, &rows, &key, &ctx(&older), true)), [("Done (69)".to_string(), 69, 60), ("Older (9)".to_string(), 9, 9)], "Older opened: every thread is on the page");
    assert!(act(&s, &rows, "side-section", "page-older", &json!({}), NOW).unwrap().open_toggle.is_some());
}
#[test] fn needs_you_is_gone_when_empty_and_bub_only_when_there_is_one() {
    let s = one(&[turn("t1", "completed", NOW - 50)]); let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let v = build(&s, &rows, &Value::Null, &ctx(&HashSet::new()));
    // nothing waits, so no Needs you; the turn that completed a minute ago is counted in Recently finished (folded by default)
    assert_eq!(ids(&v), ["recent", "active"]);
    assert_eq!((sec(&v, "recent")["fold"].as_bool(), sec(&v, "recent")["open"].as_bool(), sec(&v, "recent")["count"].as_u64(), sec(&v, "recent")["rows"].as_array().unwrap().len()), (Some(true), Some(false), Some(1), 0));
    let opened: HashSet<String> = ["sec:recent".to_string()].into();
    let vo = build(&s, &rows, &Value::Null, &ctx(&opened));
    let r = &sec(&vo, "recent")["rows"][0];
    assert_eq!((r["word"].as_str(), r["label"].as_str()), (Some("done"), Some("Done")));
    for k in ["refs", "checks", "model", "tip", "glyph"] { assert!(!r[k].is_null(), "{k}: a finished row carries its checks, its model, what it did as its tip and its glyph"); }
    // two lines, no wall of text: no third line of summary, no next step, no commit hashes or pull requests, no circle-check glyph or checks text
    assert!(r["detail"].is_null() && r["next"].is_null() && r["refs"].as_array().unwrap().is_empty());
    assert_eq!((r["glyph"].as_str(), r["checks"].as_str(), r["projectId"].as_str()), (Some(""), Some(""), Some("p1")));
    assert!(!r["icon"].is_null() && !r["css"].is_null(), "Focus row carries project badge fields");
    // two days on it has left the list (it stays on its project's page)
    let open = HashSet::new(); let mut c = ctx(&open); c.now = NOW + 50 + crate::present::home::RECENT + 1;
    assert!(sec(&build(&s, &rows, &Value::Null, &c), "recent").is_null());
}

#[test] fn recently_finished_excludes_swarm_members_and_toggles_cleanly() {
    let mut s = one(&[turn("t1", "completed", NOW - 50)]);
    for (id, name) in [("w1", "fable-a"), ("w2", "neon-b"), ("w3", "fable-c")] {
        s.apply(&tc(id, "p1", NOW - 40));
        s.apply(&turn(id, "completed", NOW - 30));
        s.threads.get_mut(id).unwrap().title = format!("{name} · Big Swarm");
        s.swarm_of.insert(id.into(), "r1".into());
    }
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let opened: HashSet<String> = ["sec:recent".to_string()].into();
    let v = build(&s, &rows, &Value::Null, &ctx(&opened));
    assert_eq!(titles(sec(&v, "recent")), ["T t1"], "swarm members (live or ended) stay rolled up under their swarm room, never flooding Recently finished");
    assert!(act(&s, &rows, "side-section", "sec:recent", &json!({}), NOW).unwrap().open_toggle.as_deref() == Some("sec:recent"));
    assert!(act(&s, &rows, "side-section", "sec:agenda", &json!({}), NOW).unwrap().open_toggle.as_deref() == Some("sec:agenda"));
}
#[test] fn a_pinned_project_leads_and_the_pin_toggles() {
    let s = world(); let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let key = rows.iter().find(|p| p.name == "Quiet one").unwrap().key.clone();
    let a = act(&s, &rows, "project-pin", &key, &json!({}), NOW).unwrap(); assert_eq!(a.sets, vec![(format!("sidebar.pin.{key}"), NOW.to_string())]);
    let mut s2 = world(); s2.apply(&set(&format!("sidebar.pin.{key}"), &NOW.to_string(), NOW)); let rows2 = merged_projects(&s2, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let v = build(&s2, &rows2, &Value::Null, &ctx(&HashSet::new()));
    assert_eq!(ids(&v)[2], "pinned"); assert_eq!(titles(sec(&v, "pinned")), ["Quiet one"]); assert!(sec(&v, "quiet").is_null(), "it left Quiet");
    assert_eq!(act(&s2, &rows2, "project-pin", &key, &json!({}), NOW).unwrap().sets[0].1, "", "pressed again: unpinned");
    assert!(act(&s, &rows, "project-pin", "no-such-key", &json!({}), NOW).is_none());
}
#[test] fn a_project_never_folds_and_lists_one_thread_besides_its_pins() {
    // Alive: one thread asking (in Needs you, not repeated under it) and two running: the newer is its one row
    let mut s = world(); s.apply(&tc("tb", "pa", NOW - 80)); s.apply(&turn("tb", "running", NOW - 70)); s.apply(&tc("tc", "pa", NOW - 60)); s.apply(&turn("tc", "running", NOW - 50));
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let v = build(&s, &rows, &Value::Null, &ctx(&HashSet::new()));
    let alive = &sec(&v, "active")["rows"][0];
    assert_eq!((alive["fold"].as_str(), alive["folded"].as_bool(), alive["under"].as_u64(), alive["rest"].as_u64()), (Some(""), Some(false), Some(0), Some(0)), "{alive}");
    assert!(titles_of(&alive["threads"]).is_empty(), "what runs is in Running"); assert_eq!(titles(sec(&v, "running")), ["T tc", "T tb"], "the newest first");
    assert_eq!((alive["running"].as_u64(), alive["needsCount"].as_u64()), (Some(3), Some(1)), "its counts stay on the row");
    assert_eq!(titles(sec(&v, "needs"))[0], "T ta", "a thread of it that asks the person is in Needs you");
    // a search still lists every hit under it
    let open = HashSet::new(); let c = Ctx { query: "T t", ..ctx(&open) };
    assert!(sec(&build(&s, &rows, &Value::Null, &c), "active")["rows"][0]["threads"].as_array().unwrap().len() >= 2);
}
fn titles_of(v: &Value) -> Vec<String> { v.as_array().unwrap().iter().map(|t| t["title"].as_str().unwrap().to_string()).collect() }
#[test] fn groups_follow_the_git_owner_then_the_folder_and_take_the_persons_name_and_moves() {
    assert_eq!(auto_group("github.com/AmericanEmbedded/fazepro", "/x/y"), ("owner:github.com/americanembedded".into(), "AmericanEmbedded".into()));
    assert_eq!(auto_group("", "/home/h/Documents/Nordic/thingy"), ("folder:/home/h/Documents/Nordic".into(), "Nordic".into()));
    let s = world(); let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let gid = "folder:/w/acme";
    assert_eq!(group_name(&s, gid, "acme"), "acme");
    let mut s2 = world(); s2.apply(&set(&format!("sidebar.group.pick.{gid}"), "Acme Corp", 1)); assert_eq!(group_name(&s2, gid, "acme"), "Acme Corp", "Haiku's name");
    s2.apply(&set(&format!("sidebar.group.name.{gid}"), "ACME", 2)); assert_eq!(group_name(&s2, gid, "acme"), "ACME", "the person's wins");
    assert!(groups_due(&s2, &rows).iter().all(|g| g.0 != gid), "a named group is not asked again");
    assert!(groups_due(&s, &rows).iter().any(|g| g.0 == gid && g.2.iter().any(|m| m.starts_with("Grouped"))));
    // rename from its field, a move to another group and to a new one
    let a = act(&s, &rows, "group-rename", gid, &json!({format!("@f.group.{gid}"): "  Acme  "}), NOW).unwrap(); assert_eq!(a.sets, vec![(format!("sidebar.group.name.{gid}"), "Acme".into())]);
    let key = rows.iter().find(|p| p.name == "Grouped").unwrap().key.clone();
    let a = act(&s, &rows, "group-move", &format!("{key}\u{1f}+Client work"), &json!({}), NOW).unwrap();
    assert_eq!(a.sets, vec![(format!("sidebar.group.of.{key}"), "custom:client-work".into()), ("sidebar.group.name.custom:client-work".into(), "Client work".into())]);
    let mut s3 = world(); for (k, v) in &a.sets { s3.apply(&set(k, v, 3)); } let rows3 = merged_projects(&s3, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let v = build(&s3, &rows3, &Value::Null, &ctx(&HashSet::new())); assert_eq!(sec(&v, "group:custom:client-work")["title"], "Client work");
}
/// Groups of one name are one group: Haiku called three folders "Personal" (one a linked machine's home) and two "American Embedded"
/// (11 Nov: the menu listed Personal four times); a move kept on any of the merged ids lands in the one group.
fn named_world() -> State {
    let old = NOW - 8 * DAY;
    let mut v = vec![set(GROUPS, "on", 1)];
    for (i, (id, root)) in [("p1", "/w/acme/one"), ("p2", "/w/stuff/two"), ("p3", "/home/someone/three"), ("p4", "/w/ae/four"), ("p5", "/w/ae-inc/five"), ("p6", "/w/nordic/six")].iter().enumerate() {
        v.push(pc(id, &id.to_uppercase(), root, old - 10)); v.push(tc(&format!("t{i}"), id, old)); v.push(turn(&format!("t{i}"), "completed", old));
    }
    for (g, n) in [("folder:/w/acme", "Personal"), ("folder:/w/stuff", "personal"), ("folder:/w/ae", "American Embedded"), ("folder:/w/ae-inc", "American  Embedded"), ("folder:/w/nordic", "Nordic")] { v.push(set(&format!("sidebar.group.pick.{g}"), n, 1)); }
    st(&v)
}
#[test] fn groups_of_one_name_are_one_group_and_keep_their_projects() {
    assert_eq!(auto_group("", "/Users/alex/x").0, "folder:~", "a Mac's home folder is the personal group too");
    assert_eq!(auto_group("", "C:\\Users\\alex\\x").0, "folder:~");
    assert_eq!(auto_group("", "/home/someone/x").0, "folder:~");
    assert_eq!(auto_group("", "/home/someone/src/x").0, "folder:/home/someone/src");
    let mut s = named_world();
    let key6 = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]).iter().find(|p| p.name == "P6").unwrap().key.clone();
    s.apply(&set(&format!("sidebar.group.of.{key6}"), "folder:/w/ae-inc", 2)); // the person moved it there before the merge
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let to = move_targets(&s, &rows);
    let labels: Vec<&str> = to.as_array().unwrap().iter().map(|g| g["label"].as_str().unwrap()).collect();
    assert_eq!(labels, ["American Embedded", "Personal"], "each group once ({to})");
    let open: HashSet<String> = ["sec:group:folder:/w/acme".to_string(), "sec:group:folder:/w/ae".to_string()].into();
    let v = build(&s, &rows, &Value::Null, &ctx(&open));
    let groups: Vec<String> = ids(&v).into_iter().filter(|i| i.starts_with("group:")).collect();
    assert_eq!(groups, ["group:folder:/w/ae", "group:folder:/w/acme"], "{v}");
    let mut t = titles(sec(&v, "group:folder:/w/acme")); t.sort(); assert_eq!(t, ["P1", "P2", "P3"]);
    let mut t = titles(sec(&v, "group:folder:/w/ae")); t.sort(); assert_eq!(t, ["P4", "P5", "P6"], "the move kept on a merged id stays");
    // renaming the merged group names each of its ids, so it stays one group
    let a = act(&s, &rows, "group-rename", "folder:/w/ae\u{1f}AE", &json!({}), NOW).unwrap();
    let mut keys: Vec<&str> = a.sets.iter().map(|x| x.0.as_str()).collect(); keys.sort();
    assert_eq!(keys, ["sidebar.group.name.folder:/w/ae", "sidebar.group.name.folder:/w/ae-inc"]);
    // two groups the person names alike are one
    let mut s2 = named_world(); s2.apply(&set("sidebar.group.name.folder:/w/nordic", "personal", 3));
    let rows2 = merged_projects(&s2, &[], &|_| false, &|_| String::new(), "desk", &[]);
    assert_eq!(move_targets(&s2, &rows2).as_array().unwrap().len(), 2, "Nordic renamed Personal joined Personal");
    // a move to a merged id writes the group's own id; a new group of an existing name joins it
    let a = act(&s, &rows, "group-move", &format!("{key6}\u{1f}folder:/w/stuff"), &json!({}), NOW).unwrap();
    assert_eq!(a.sets, vec![(format!("sidebar.group.of.{key6}"), "folder:/w/acme".to_string())]);
    let a = act(&s, &rows, "group-move", &format!("{key6}\u{1f}+Personal"), &json!({}), NOW).unwrap();
    let mut s3 = named_world(); for (k, v) in &a.sets { s3.apply(&set(k, v, 4)); }
    let rows3 = merged_projects(&s3, &[], &|_| false, &|_| String::new(), "desk", &[]);
    assert_eq!(move_targets(&s3, &rows3).as_array().unwrap().iter().filter(|g| g["label"] == "Personal").count(), 1);
}
fn menu_ids(m: &Value) -> Vec<String> { m.as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap().to_string()).collect() }
#[test] fn a_project_row_has_the_whole_menu() {
    let s = named_world(); let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let open: HashSet<String> = ["sec:group:folder:/w/acme".to_string()].into();
    let v = build(&s, &rows, &Value::Null, &ctx(&open));
    let p1 = sec(&v, "group:folder:/w/acme")["rows"].as_array().unwrap().iter().find(|r| r["title"] == "P1").unwrap().clone();
    let m = &p1["menu"];
    assert_eq!(menu_ids(m), ["pin", "swarm", "new-folder", "rename", "badge", "open", "move", "wait", "quiet", "remove"]);
    let labels: Vec<&str> = m.as_array().unwrap().iter().map(|i| i["label"].as_str().unwrap()).collect();
    assert_eq!(labels, ["Pin project", "New swarm", "New folder\u{2026}", "Rename", "Badge", "Open folder", "Move to group", "Waiting on", "Make quiet", "Remove project"]);
    let rm = &m[9]; assert_eq!((rm["action"].as_str(), rm["value"].as_str(), rm["confirm"].as_bool()), (Some("proj-remove"), Some("p1"), Some(true)), "Remove asks first and names the project here");
    assert_eq!(m[5]["value"], "/w/acme/one");
    // Move to group: every other group once, never the one it is in, then New group…
    let sub: Vec<&str> = m[6]["sub"].as_array().unwrap().iter().map(|i| i["label"].as_str().unwrap()).collect();
    assert_eq!(sub, ["American Embedded", "Nordic", "New group\u{2026}"]);
    assert_eq!(m[6]["sub"][0]["value"], format!("{}\u{1f}folder:/w/ae", p1["nav"].as_str().unwrap()));
    assert_eq!(m[6]["sub"][2]["action"], "group-new-start");
    // New group… asks a name in the rename bar; its save makes the group with the project in it
    let key = p1["nav"].as_str().unwrap();
    let a = act(&s, &rows, "group-new-start", key, &json!({}), NOW).unwrap();
    assert!(a.drafts.contains(&("@ren.kind".to_string(), "group-new".to_string())) && a.drafts.contains(&("@ren".to_string(), key.to_string())));
    assert_eq!(new_group_sets(key, "  Clients "), Some(vec![(format!("sidebar.group.of.{key}"), "custom:clients".into()), ("sidebar.group.name.custom:clients".into(), "Clients".into())]));
    assert_eq!(new_group_sets(key, "  "), None);
}
#[test] fn a_project_made_quiet_is_in_quiet_until_something_new_happens_or_it_is_brought_back() {
    let s = world(); let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let key = rows.iter().find(|p| p.name == "Recent").unwrap().key.clone();
    let a = act(&s, &rows, "project-archive", &key, &json!({}), NOW).unwrap();
    assert_eq!(a.sets, vec![(format!("sidebar.archived.{key}"), NOW.to_string()), (format!("sidebar.pin.{key}"), String::new())]);
    let mut s2 = world(); for (k, v) in &a.sets { s2.apply(&set(k, v, NOW)); }
    let rows2 = merged_projects(&s2, &[], &|_| false, &|_| String::new(), "desk", &[]);
    // in Quiet with the projects nothing happened in; there is no Archived section
    let open: HashSet<String> = ["sec:quiet".to_string()].into(); let v = build(&s2, &rows2, &Value::Null, &ctx(&open));
    assert!(!ids(&v).contains(&"archived".to_string()));
    assert!(!titles(sec(&v, "active")).contains(&"Recent".to_string())); assert!(titles(sec(&v, "quiet")).contains(&"Recent".to_string()));
    // the project the open thread is in goes too: Make quiet acts at once
    let mut c = ctx(&open); c.selected = "tr"; assert!(titles(sec(&build(&s2, &rows2, &Value::Null, &c), "quiet")).contains(&"Recent".to_string()));
    let r = sec(&v, "quiet")["rows"].as_array().unwrap().iter().find(|r| r["title"] == "Recent").unwrap().clone();
    assert_eq!(r["quiet"], true); assert_eq!(r["menu"].as_array().unwrap().iter().find(|i| i["id"] == "quiet").unwrap()["label"], "Back to Active");
    assert_eq!(act(&s2, &rows2, "project-archive", &key, &json!({}), NOW).unwrap().sets, vec![(format!("sidebar.archived.{key}"), String::new())], "again: back to Active");
    assert_eq!(act(&s2, &rows2, "project-pin", &key, &json!({}), NOW).unwrap().sets, vec![(format!("sidebar.pin.{key}"), NOW.to_string()), (format!("sidebar.archived.{key}"), String::new())], "pinned: back from Quiet");
    // something new in it: back in Active by itself, and its menu offers Make quiet again
    let mut s3 = world(); s3.apply(&set(&format!("sidebar.archived.{key}"), &(NOW - 5).to_string(), NOW - 5)); s3.apply(&turn("tr", "running", NOW - 1));
    let rows3 = merged_projects(&s3, &[], &|_| false, &|_| String::new(), "desk", &[]); let v3 = build(&s3, &rows3, &Value::Null, &ctx(&open));
    let r3 = sec(&v3, "active")["rows"].as_array().unwrap().iter().find(|r| r["title"] == "Recent").expect("back in Active").clone();
    assert_eq!(r3["menu"].as_array().unwrap().iter().find(|i| i["id"] == "quiet").unwrap()["label"], "Make quiet");
    assert!(act(&s, &rows, "project-archive", "nope", &json!({}), NOW).is_none());
}
// ---- the project page and Ctrl+K --------------------------------------------------------------------------------------------
#[test] fn the_project_page_lists_running_needs_recent_and_done_behind_its_count() {
    let s = st(&[pc("p1", "Proj", "/n/p", NOW - 100), tc("a", "p1", NOW - 90), turn("a", "running", NOW - 10), tc("b", "p1", NOW - 80), ask("q", "b", "input"),
                 tc("c", "p1", NOW - 70), tc("d", "p1", NOW - 60), turn("d", "completed", NOW - 50), json!({"$":"ThreadSettled","id":"d","manual":false,"at":NOW-40}),
                 tc("e", "p1", NOW - 30), json!({"$":"ThreadArchived","id":"e","archived":true,"at":NOW-20})]);
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let open = HashSet::new(); let pg = page(&s, &rows, &rows[0].key, &ctx(&open), false);
    let secs = pg["sections"].as_array().unwrap();
    assert_eq!(secs.iter().map(|x| x["id"].as_str().unwrap()).collect::<Vec<_>>(), ["running", "needs", "recent", "done"]);
    assert_eq!(titles(&secs[0]), ["T a"]); assert_eq!(titles(&secs[1]), ["T b"]); assert_eq!(titles(&secs[2]), ["T c"]);
    assert_eq!(secs[3]["title"], "Done (2)"); assert!(secs[3]["rows"].as_array().unwrap().is_empty(), "folded");
    let mut done = titles(&page(&s, &rows, &rows[0].key, &ctx(&open), true)["sections"][3]); done.sort();
    assert_eq!(done, ["T d", "T e"], "an archived thread is a settled one now: in Done, never out of sight");
    assert!(page(&s, &rows, "nope", &ctx(&open), false).is_null());
}
#[test] fn ctrl_k_lists_every_project_and_thread_waiting_ones_first() {
    let s = world(); let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let open = HashSet::new(); let j = jump(&s, &rows, &ctx(&open)); let a = j.as_array().unwrap();
    assert_eq!(a.iter().filter(|x| x["kind"] == "project").count(), 5); assert_eq!(a.iter().filter(|x| x["kind"] == "thread").count(), 5, "the hidden threads too");
    assert_eq!(a[0]["label"], "T ta"); assert_eq!(a[0]["action"], "select"); assert_eq!(a[0]["value"], "h|ta");
    let p = a.iter().find(|x| x["kind"] == "project").unwrap(); assert_eq!(p["action"], "project-page");
}
#[test] fn the_section_actions_refuse_what_is_not_theirs() {
    let s = world(); let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    assert!(act(&s, &rows, "side-section", "sec:quiet", &json!({}), NOW).unwrap().open_toggle.is_some());
    assert!(act(&s, &rows, "side-section", "settings", &json!({}), NOW).is_none());
    assert!(act(&s, &rows, "project-page", "nope", &json!({}), NOW).is_none());
    assert_eq!(act(&s, &rows, "project-page", "", &json!({}), NOW).unwrap().page.as_deref(), Some(""), "the page shuts");
    assert!(act(&s, &rows, "group-move", "no-separator", &json!({}), NOW).is_none());
    assert!(act(&s, &rows, "other", "", &json!({}), NOW).is_none());
}

#[test] fn every_stop_from_before_this_build_counts_as_seen_and_one_after_it_shows() {
    let since = NOW - 100;
    let s = st(&[pc("p1", "P", "/n/p", 1), tc("a", "p1", 2), turn("a", "failed", NOW - 10 * DAY), tc("b", "p1", 3), turn("b", "interrupted", NOW - 200),
                 tc("c", "p1", 4), turn("c", "failed", NOW - 10 * DAY), ask("q", "c", "approval"), tc("d", "p1", 5), turn("d", "failed", NOW - 50),
                 set("sidebar.looked.since", &since.to_string(), since)]);
    assert!(!visible(&s, "a") && !visible(&s, "b"), "stops before the baseline: seen, however recent"); assert!(visible(&s, "c"), "an ask always shows"); assert!(visible(&s, "d"), "a stop after it shows");
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    assert_eq!(titles(sec(&build(&s, &rows, &Value::Null, &ctx(&HashSet::new())), "needs")), ["T c", "T d"]);
    let pg = page(&s, &rows, &rows[0].key, &ctx(&HashSet::new()), true); let all: Vec<String> = pg["sections"].as_array().unwrap().iter().flat_map(titles).collect();
    assert!(all.contains(&"T a".to_string()) && all.contains(&"T b".to_string()), "still on the project page: {all:?}");
}
#[test] fn only_the_persons_own_stops_need_them_and_backend_chatter_never_shows() {
    let bot = json!({"$":"BotSet","id":"b1","name":"Mail","thread":"tb","look":1,"at":5});
    let evs = vec![pc("p1", "P", "/n/p", 1),
        tc("tb", "p1", 2), turn("tb", "failed", NOW - 50),                                                       // a bot's chat
        tc("tk", "p1", 3), json!({"$":"TaskDelegated","task":"k","parent":"tl","child":"tk","depth":1,"at":NOW-60}), turn("tk", "interrupted", NOW - 40), // a delegated child
        tc("tl", "p1", 4), turn("tl", "failed", NOW - 30),                                                      // the person's own (the child's parent)
        tc("tn", "p1", 5), set("launch.tn", "Ltl", NOW - 70), turn("tn", "failed", NOW - 20),                 // a lead launched it for the person
        tc("tm", "p1", 6), set("launch.tm", "Ltb", NOW - 70), turn("tm", "failed", NOW - 20),                 // a bot launched it
        tc("tr", "p1", 7), json!({"$":"RunSet","thread":"tr","bot":"b1","conv":"","mail":"","at":NOW-70}), turn("tr", "failed", NOW - 20)]; // a routine's or mail run
    let mut s = State::new(); s.lean = true; for e in &evs { s.apply(e); } s.apply(&bot);
    for id in ["tb", "tk", "tm", "tr"] { assert!(!own(&s, id), "{id}"); assert!(!visible(&s, id), "{id} is backend chatter"); }
    // the uberbot is a bot, but what it launches is the person's (ThreadLaunched sets launch.<t>)
    let mut u = State::new(); u.lean = true; for e in &evs { u.apply(e); } u.apply(&bot);
    u.apply(&json!({"$":"UberSet","bot":"b1","uid":"u","at":6})); u.apply(&json!({"$":"ThreadLaunched","id":"tm","by":"tb","report":true,"at":7}));
    assert!(own(&u, "tm") && visible(&u, "tm"), "launched by the uberbot: the person's");
    for id in ["tl", "tn"] { assert!(own(&s, id), "{id}"); assert!(visible(&s, id), "{id}"); }
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    assert_eq!(titles(sec(&build(&s, &rows, &Value::Null, &ctx(&HashSet::new())), "needs")), ["T tn", "T tl"]);
    assert!(look(&s, "tb", NOW).is_empty(), "no look mark for a thread that never shows");
    // the bot's chat asking the person is in Needs you all the same
    s.apply(&ask("q", "tb", "question")); let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    assert!(titles(sec(&build(&s, &rows, &Value::Null, &ctx(&HashSet::new())), "needs")).contains(&"T tb".to_string()));
}
#[test] fn a_stop_that_carries_on_by_itself_is_not_abnormal_and_one_written_to_leaves() {
    let s = one(&[turn("t1", "running", NOW - 60), turn("t1", "interrupted", NOW - 50), set("carry.wait.t1", "1", NOW - 50)]);
    assert_eq!(status(&s, "t1"), "running", "the restart's line will carry it on");
    // the person writes to a failed thread: it runs, then is done; neither is a stop
    let s = one(&[turn("t1", "failed", NOW - 50), json!({"$":"MessagePosted","thread":"t1","msg":"m","role":"user","text":"again","at":NOW-40}), turn("t1", "running", NOW - 40)]);
    assert_eq!(status(&s, "t1"), "running");
    let s = one(&[turn("t1", "failed", NOW - 50), turn("t1", "running", NOW - 40), turn("t1", "completed", NOW - 30)]);
    assert!(!visible(&s, "t1"), "resumed (failover, a retry) and done: not abnormal");
}
#[test] fn an_off_machines_stop_is_listed_dimmed_but_only_its_ask_is_in_needs_you() {
    let reg = vec![RegProject { key: "k".into(), name: "Far".into(), origin: "".into(), machines: vec![RegMachine { machine: "desktop".into(), id: "p9".into(), folder: "/d".into(), seen: NOW }],
        threads: vec![RegThread { machine: "desktop".into(), id: "x".into(), title: "broke".into(), status: "failed".into(), activity: NOW - 9, pinned: false }] }];
    let s = st(&[]); let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "laptop", &reg);
    let v = build(&s, &rows, &Value::Null, &ctx(&HashSet::new()));
    assert!(sec(&v, "needs").is_null()); assert_eq!(sec(&v, "active")["rows"][0]["threads"][0]["off"], true);
}
#[test] fn an_ask_outside_every_project_is_in_needs_you() {
    let s = st(&[pc("p1", "P", "/n/p", 1), tc("x", "", NOW - 50), ask("q", "x", "question")]);
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let v = build(&s, &rows, &Value::Null, &ctx(&HashSet::new()));
    assert_eq!(titles(sec(&v, "needs")), ["T x"]); assert_eq!(sec(&v, "needs")["rows"][0]["project"], "Chats with no project");
}

/// The sections a real log gives, from a copy (`BP_SIDEBAR_LOG=<copy of events.jsonl> cargo test -- --ignored census_of_a_log --nocapture`): the
/// counts the person would see after upgrading (the baseline written at the log's end, as a first start does). Never run on the live file.
#[test] #[ignore] fn census_of_a_log() {
    use std::io::BufRead;
    let Ok(path) = std::env::var("BP_SIDEBAR_LOG") else { return };
    let mut s = State::new(); s.lean = true; let mut last = 0u64;
    for l in std::io::BufReader::new(std::fs::File::open(&path).unwrap()).lines().map_while(Result::ok) {
        if let Ok(v) = serde_json::from_str::<Value>(&l) { last = last.max(v["at"].as_u64().unwrap_or(0)); } s.apply_line(&l);
    }
    let now = std::env::var("BP_SIDEBAR_NOW").ok().and_then(|v| v.parse().ok()).unwrap_or(last);
    if std::env::var("BP_SIDEBAR_NO_BASELINE").is_err() { s.apply(&set("sidebar.looked.since", &now.to_string(), now)); }
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let open = HashSet::new(); let c = Ctx { hub: "", now, query: "", open: &open, selected: "" };
    let v = build(&s, &rows, &Value::Null, &c);
    let top: usize = v.as_array().unwrap().iter().filter(|x| x["kind"] == "projects").flat_map(|x| x["rows"].as_array().cloned().unwrap_or_default()).map(|p| p["threads"].as_array().map_or(0, |t| t.len())).sum();
    println!("census: sections {:?}", ids(&v));
    for x in v.as_array().unwrap() { println!("census: {} count={} rows={}", x["id"], x["count"], x["rows"].as_array().map_or(0, |r| r.len())); }
    println!("census: thread rows under shown projects {top}");
    for r in sec(&v, "needs")["rows"].as_array().into_iter().flatten() { println!("census: needs  {} | {} | {} | {}", r["want"], r["word"], r["project"], r["title"]); }
    for r in sec(&v, "active")["rows"].as_array().into_iter().flatten() { println!("census: active {} running={} threads={}", r["title"], r["running"], r["threads"].as_array().map_or(0, |t| t.len())); }
}

#[test] fn finished_swarms_are_counted_closed_and_rendered_newest_first_when_open() {
    let mut events = vec![pc("p1", "P", "/n/p", NOW - 90 * DAY), tc("a", "p1", NOW - 90 * DAY)];
    for i in 1..=100 {
        events.push(json!({"$":"RoomSet","id":format!("r{i}"),"name":format!("S {i}"),"members":"thread:a","kind":"swarm","project":"p1","state":"done","at":NOW-i}));
    }
    let s = st(&events);
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let folded = build(&s, &rows, &Value::Null, &ctx(&HashSet::new()));
    assert_eq!(sec(&folded, "recent")["count"], 100);
    assert_eq!(sec(&folded, "recent")["rows"], json!([]));
    let opened = build(&s, &rows, &Value::Null, &ctx(&["sec:recent".to_string()].into()));
    let shown = sec(&opened, "recent")["rows"].as_array().unwrap();
    assert_eq!(shown.len(), PAGE.min(100));
    assert_eq!(shown[0]["nav"], "@room:r1");
}

#[test] fn a_live_swarm_is_one_row_under_its_project_and_in_needs_you_when_it_waits_on_the_person() {
    let room = |id: &str, state: &str, reason: &str| json!({"$":"RoomSet","id":id,"name":format!("S {id}"),"members":"thread:a\nthread:b","kind":"swarm","project":"p1","state":state,"reason":reason,"at":NOW-30});
    // an old project whose only life is a running swarm: the swarm's row, the project Active, the members never rows of their own
    let s = st(&[pc("p1", "P", "/n/p", NOW - 90 * DAY), tc("a", "p1", NOW - 90 * DAY), tc("b", "p1", NOW - 90 * DAY), turn("a", "running", NOW - 40), turn("b", "failed", NOW - 90 * DAY), room("r1", "", "")]);
    assert!(!visible(&s, "a") && !visible(&s, "b") && !own(&s, "b"), "members: the swarm's row stands for them");
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let v = build(&s, &rows, &Value::Null, &ctx(&HashSet::new()));
    // b's failed turn makes the swarm "failed" (sidebar::live_swarms): Needs you, opening the swarm's page
    let n = sec(&v, "needs"); assert_eq!(n["rows"][0]["kind"], "swarm"); assert_eq!(n["rows"][0]["nav"], "@room:r1"); assert_eq!(n["rows"][0]["title"], "S r1");
    let p = &sec(&v, "active")["rows"][0]; assert_eq!(p["title"], "P"); assert!(p["threads"].as_array().unwrap().is_empty(), "no member row: {p}");
    // a running swarm: a row under its project, counted running, not in Needs you
    let s2 = st(&[pc("p1", "P", "/n/p", NOW - 90 * DAY), tc("a", "p1", NOW - 90 * DAY), tc("b", "p1", NOW - 90 * DAY), turn("a", "running", NOW - 40), room("r1", "", "")]);
    let rows2 = merged_projects(&s2, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let v2 = build(&s2, &rows2, &Value::Null, &ctx(&HashSet::new()));
    assert!(sec(&v2, "needs").is_null());
    let p2 = &sec(&v2, "active")["rows"][0]; assert!(p2["swarms"].as_array().unwrap().is_empty(), "not repeated under its project"); assert!(p2["running"].as_u64().unwrap() >= 1);
    let r2 = &sec(&v2, "running")["rows"][0]; assert_eq!(r2["nav"], "@room:r1"); assert_eq!(r2["members"], 2);
    // a guard's pause asks the person; a member's ask does too
    for evs in [vec![room("r1", "paused", "circular")], vec![room("r1", "", ""), ask("q", "a", "question")]] {
        let mut e = vec![pc("p1", "P", "/n/p", 1), tc("a", "p1", 2), tc("b", "p1", 3)]; e.extend(evs);
        let s3 = st(&e); let rows3 = merged_projects(&s3, &[], &|_| false, &|_| String::new(), "desk", &[]);
        let n3 = sec(&build(&s3, &rows3, &Value::Null, &ctx(&HashSet::new())), "needs").clone();
        assert_eq!(n3["count"], 1, "{n3}"); assert_eq!(n3["rows"][0]["kind"], "swarm"); assert_eq!(n3["rows"][0]["word"], "needs");
    }
    // one that is over is no row; Ctrl+K reaches a live one and its project's page lists it
    let s4 = st(&[pc("p1", "P", "/n/p", 1), tc("a", "p1", 2), tc("b", "p1", 3), room("r1", "done", "")]);
    let rows4 = merged_projects(&s4, &[], &|_| false, &|_| String::new(), "desk", &[]);
    assert!(sec(&build(&s4, &rows4, &Value::Null, &ctx(&HashSet::new())), "needs").is_null());
    let j = jump(&s2, &rows2, &ctx(&HashSet::new())); assert!(j.as_array().unwrap().iter().any(|x| x["kind"] == "swarm" && x["action"] == "room" && x["value"] == "h|r1"));
    let pg = page(&s2, &rows2, &rows2[0].key, &ctx(&HashSet::new()), false); assert_eq!(pg["sections"][0]["rows"][0]["kind"], "swarm");
}

// ---- finished threads: counted on the project's row, and the one on show listed under it -----------------------------------
#[test] fn the_one_row_besides_the_pins_is_the_open_thread_and_what_runs_is_in_running() {
    let s = one(&[tc("t2", "p1", NOW - 80), tc("t3", "p1", NOW - 70), turn("t1", "completed", NOW - 50), turn("t2", "completed", NOW - 40),
        json!({"$":"ThreadSettled","id":"t2","manual":true,"at":NOW-30}), turn("t3", "running", NOW - 20)]);
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]); let open = HashSet::new();
    let row = |s: &State, sel: &'static str| { let rows = merged_projects(s, &[], &|_| false, &|_| String::new(), "desk", &[]); let c = Ctx { selected: sel, ..ctx(&open) }; sec(&build(s, &rows, &Value::Null, &c), "active")["rows"][0].clone() };
    let _ = rows;
    let r = row(&s, ""); assert_eq!((titles_of(&r["threads"]), r["rest"].as_u64(), r["running"].as_u64()), (vec![], Some(0), Some(1)), "the running one is in Running, counted here; no count of the rest");
    assert_eq!(titles_of(&row(&s, "t2")["threads"]), ["T t2"], "the one on show has the row");
    assert_eq!(titles_of(&row(&s, "t3")["threads"]), ["T t3"], "the running one too, while it is the one on show");
    // nothing runs: the thread on show has the row, and leaves when another is opened
    let s = one(&[tc("t2", "p1", NOW - 80), turn("t1", "completed", NOW - 50), turn("t2", "completed", NOW - 40), json!({"$":"ThreadSettled","id":"t2","manual":true,"at":NOW-30})]);
    assert_eq!(titles_of(&row(&s, "t2")["threads"]), ["T t2"]);
    assert_eq!(titles_of(&row(&s, "t1")["threads"]), ["T t1"]);
}

/// New subthread opens on an empty child: it is listed one step in under its parent (the parent's row added where only the one on show is
/// listed), in both sidebar modes; a subthread not on show is not moved.
#[test] fn an_empty_subthread_on_show_is_listed_under_its_parent() {
    let s = one(&[turn("t1", "completed", NOW - 50), tc("t9", "p1", NOW - 10), json!({"$":"ThreadParentSet","id":"t9","parent":"t1","at":NOW-10}), set("thread.tree.t1", "1", NOW - 10)]);
    let open = HashSet::new();
    let row = |s: &State, sel: &'static str| { let rows = merged_projects(s, &[], &|_| false, &|_| String::new(), "desk", &[]); let c = Ctx { selected: sel, ..ctx(&open) }; sec(&build(s, &rows, &Value::Null, &c), "active")["rows"][0].clone() };
    let r = row(&s, "t9"); let th = r["threads"].as_array().unwrap();
    assert_eq!(titles_of(&r["threads"]), ["T t1", "T t9"], "the parent, then the new subthread");
    assert_eq!((th[0]["depth"].as_u64(), th[1]["depth"].as_u64(), th[1]["id"].as_str()), (Some(0), Some(1), Some("h|t9")));
    assert_eq!(titles_of(&row(&s, "t1")["threads"]), ["T t1"], "the parent on show: as before");
    let every = one(&[turn("t1", "completed", NOW - 50), tc("t9", "p1", NOW - 10), json!({"$":"ThreadParentSet","id":"t9","parent":"t1","at":NOW-10}), set(ATTENTION, "off", NOW - 5)]);
    let r = row(&every, "t9"); let th = r["threads"].as_array().unwrap();
    let at = |id: &str| th.iter().position(|x| x["id"] == id).unwrap();
    assert_eq!((at("h|t9"), th[at("h|t9")]["depth"].as_u64()), (at("h|t1") + 1, Some(1)), "every thread listed: right under its parent, one step in");
}

// ---- #1186: "Only threads that need attention" (on by default) or every thread --------------------------------------------------
/// On (unset, a new install's and an existing one's alike): under the project its pin and the one thread that runs; the ask is in Needs you.
/// Off: every thread the person has not settled or archived is listed under it, the ask too, pins first, then the newest; one the clock
/// settled stays; the row folds by its chevron, unless the thread on show is under it.
#[test] fn the_thread_list_shows_what_needs_attention_by_default_and_every_thread_when_that_is_off() {
    let settle = |id: &str, manual: bool, at: u64| json!({"$":"ThreadSettled","id":id,"manual":manual,"at":at});
    let evs = vec![tc("t2", "p1", NOW - 85), tc("t3", "p1", NOW - 80), tc("t4", "p1", NOW - 75), tc("t5", "p1", NOW - 70), tc("t6", "p1", NOW - 65), tc("t7", "p1", NOW - 60), tc("t8", "p1", NOW - 55),
        turn("t2", "completed", NOW - 50), turn("t3", "running", NOW - 45), turn("t4", "completed", NOW - 44), settle("t4", false, NOW - 43),
        turn("t5", "completed", NOW - 42), settle("t5", true, NOW - 41), json!({"$":"ThreadArchived","id":"t6","archived":true,"at":NOW-40}),
        ask("q7", "t7", "question"), turn("t8", "completed", NOW - 38), json!({"$":"ThreadPinned","id":"t8","pinned":true,"at":NOW-37})];
    let open = HashSet::new();
    let view = |s: &State, sel: &'static str| { let rows = merged_projects(s, &[], &|_| false, &|_| String::new(), "desk", &[]); let c = Ctx { selected: sel, ..ctx(&open) }; build(s, &rows, &Value::Null, &c) };
    let s = one(&evs);
    assert!(attention_only(&s), "on unless the person turns it off");
    let v = view(&s, ""); let p = &sec(&v, "active")["rows"][0];
    assert_eq!(titles_of(&p["threads"]), ["T t8"], "the pin"); assert_eq!(titles_of(&sec(&v, "running")["rows"]), ["T t3"], "what runs is in Running");
    assert_eq!(titles_of(&sec(&v, "needs")["rows"]), ["T t7"]);
    assert_eq!((p["fold"].as_str(), p["folded"].as_bool()), (Some("project-fold"), Some(false)), "its rows fold under a chevron");
    let mut off = evs.clone(); off.push(set(ATTENTION, "off", NOW - 1));
    let s = one(&off);
    assert!(!attention_only(&s));
    let v = view(&s, ""); let p = &sec(&v, "active")["rows"][0];
    let t = titles_of(&p["threads"]);
    assert_eq!(t[0], "T t8", "the pin first");
    let mut rest = t[1..].to_vec(); rest.sort();
    assert_eq!(rest, ["T t1", "T t3", "T t7"], "active/unsettled threads stay directly under the project: {t:?}");
    let acts: Vec<u64> = p["threads"].as_array().unwrap()[1..].iter().map(|r| r["activity"].as_u64().unwrap()).collect();
    assert!(acts.windows(2).all(|w| w[0] >= w[1]), "newest first: {acts:?}");
    assert_eq!((p["doneCount"].as_u64(), p["doneOpen"].as_bool(), p["done"].as_array().unwrap().len()), (Some(4), Some(false), 0), "completed and settled threads collapse into Done (4) by default: {p}");
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]); let key = rows[0].key.clone();
    assert_eq!(p["doneToggle"].as_str(), Some(format!("proj-done:{key}").as_str()));
    assert_eq!(act(&s, &rows, "side-section", &format!("proj-done:{key}"), &json!({}), NOW).unwrap().open_toggle.as_deref(), Some(format!("proj-done:{key}").as_str()));
    assert!(act(&s, &rows, "side-section", "proj-done:nope", &json!({}), NOW).is_none());
    let done_open_set: HashSet<String> = [format!("proj-done:{key}")].into();
    let v_done_open = build(&s, &rows, &Value::Null, &ctx(&done_open_set));
    let p_open = &sec(&v_done_open, "active")["rows"][0];
    assert_eq!(p_open["doneOpen"], true);
    assert_eq!(titles_of(&p_open["done"]), ["T t5", "T t4", "T t2", "T t6"], "expanded Done fold lists completed and settled threads newest first");
    assert_eq!(p_open["done"][2]["settle"], "h|t2", "unsettled completed thread still exposes settle when expanded");
    assert_eq!(p_open["done"][3]["settle"], "", "archived (settled) thread does not");
    assert_eq!(p_open["done"][0]["settle"], "", "manually settled thread does not");
    assert_eq!(p_open["done"][1]["settle"], "", "clock-settled thread does not");
    assert_eq!(titles_of(&sec(&v, "needs")["rows"]), ["T t7"], "Needs you is the same");
    assert_eq!((p["fold"].as_str(), p["folded"].as_bool(), p["under"].as_u64()), (Some("project-fold"), Some(false), Some(8)));
    // the chevron folds them (the hub's project-fold), and the thread on show opens the row again
    let a = act(&s, &rows, "project-fold", &key, &json!({}), NOW).unwrap();
    let mut folded = off.clone(); for (k, v) in &a.sets { folded.push(set(k, v, NOW)); }
    let s = one(&folded);
    let p = sec(&view(&s, ""), "active")["rows"][0].clone();
    assert_eq!((p["folded"].as_bool(), p["threads"].as_array().unwrap().len(), p["doneCount"].as_u64().unwrap_or(0), p["done"].as_array().map_or(0, Vec::len)), (Some(true), 0, 0, 0));
    let v_sel = view(&s, "t2");
    let p_sel = &sec(&v_sel, "active")["rows"][0];
    assert_eq!(p_sel["folded"], false, "the open thread's project is never folded away");
    assert_eq!(p_sel["threads"].as_array().unwrap().len(), 5, "the single selected Done thread stays visible without expanding the rest of Done");
    assert_eq!(p_sel["doneCount"], 3, "the remaining three Done threads stay collapsed");
    // the search lists what matches either way
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]); let c = Ctx { query: "t5", ..ctx(&open) };
    assert_eq!(titles_of(&sec(&build(&s, &rows, &Value::Null, &c), "active")["rows"][0]["threads"]), ["T t5"]);
    // the Settings row, under Appearance
    let r = crate::present::settings::view(&s, &json!({"drafts":{"@settings.page":"appearance"}}), &json!({}));
    let row = r["rows"].as_array().unwrap().iter().find(|r| r["label"] == "Only threads that need attention").expect("the row").clone();
    assert_eq!(row["buttons"].as_array().unwrap().iter().map(|b| (b["value"].as_str().unwrap(), b["on"].as_bool().unwrap())).collect::<Vec<_>>(), [("sidebar.attention=on", false), ("sidebar.attention=off", true)]);
}

#[test] fn settled_and_done_threads_collapse_into_project_fold_and_unsettled_threads_expose_settle() {
    let settle_ev = |id: &str, manual: bool, at: u64| json!({"$":"ThreadSettled","id":id,"manual":manual,"at":at});
    let unsettle_ev = |id: &str, at: u64| json!({"$":"ThreadUnsettled","id":id,"at":at});
    let mut evs = vec![
        tc("t_run", "p1", NOW - 90), turn("t_run", "running", NOW - 10),
        tc("t_need", "p1", NOW - 85), ask("q_need", "t_need", "approval"),
        tc("t_fail", "p1", NOW - 80), turn("t_fail", "failed", NOW - 20),
        tc("t_pin", "p1", NOW - 75), turn("t_pin", "completed", NOW - 30), json!({"$":"ThreadPinned","id":"t_pin","pinned":true,"at":NOW-29}),
        tc("t_done_3h", "p1", NOW - 70), turn("t_done_3h", "completed", NOW - 3 * 3600),
        tc("t_done_1d", "p1", NOW - 65), turn("t_done_1d", "completed", NOW - 86400),
        tc("t_settled", "p1", NOW - 60), turn("t_settled", "completed", NOW - 2 * 86400), settle_ev("t_settled", true, NOW - 86400),
        set(ATTENTION, "off", NOW - 1),
    ];
    let s = one(&evs);
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let key = rows[0].key.clone();
    let v = build(&s, &rows, &Value::Null, &ctx(&HashSet::new()));
    let p = &sec(&v, "active")["rows"][0];
    let active_titles = titles_of(&p["threads"]);
    assert_eq!(active_titles, ["T t_pin", "T t_run", "T t_fail", "T t_need", "T t1"], "active/pinned/failed/idle stay visible under project: {active_titles:?}");
    assert_eq!(p["doneCount"], 3);
    assert_eq!(p["doneOpen"], false);
    assert!(p["done"].as_array().unwrap().is_empty());

    // Unsettled non-running threads expose `settle`, and header tools expose Settle / Settled
    let fail_row = p["threads"].as_array().unwrap().iter().find(|r| r["id"] == "h|t_fail").unwrap();
    let pin_row = p["threads"].as_array().unwrap().iter().find(|r| r["id"] == "h|t_pin").unwrap();
    let run_row = p["threads"].as_array().unwrap().iter().find(|r| r["id"] == "h|t_run").unwrap();
    assert_eq!(fail_row["settle"], "h|t_fail");
    assert_eq!(pin_row["settle"], "h|t_pin");
    assert_eq!(run_row["settle"], "");
    let tools_done = crate::present::keys::tools(Turn::Completed, false, crate::present::keys::settled(&s, "t_done_3h"), false, false);
    assert!(tools_done.iter().any(|t| t["action"] == "settle" && t["label"] == "Settle"));
    let tools_settled = crate::present::keys::tools(Turn::Completed, false, crate::present::keys::settled(&s, "t_settled"), false, false);
    assert!(tools_settled.iter().any(|t| t["action"] == "unsettle" && t["label"] == "Settled"));

    // Settling t_fail moves it into the collapsed Done fold; unsettling t_settled brings it back to active threads
    evs.push(settle_ev("t_fail", true, NOW));
    evs.push(unsettle_ev("t_settled", NOW));
    let s2 = one(&evs);
    let rows2 = merged_projects(&s2, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let v2 = build(&s2, &rows2, &Value::Null, &ctx(&HashSet::new()));
    let p2 = &sec(&v2, "active")["rows"][0];
    let active2 = titles_of(&p2["threads"]);
    assert!(!active2.contains(&"T t_fail".to_string()), "settled thread moved into collapsed fold: {active2:?}");
    assert!(active2.contains(&"T t_settled".to_string()), "unsettled thread returned to active list: {active2:?}");
    let unsettled_row = p2["threads"].as_array().unwrap().iter().find(|r| r["id"] == "h|t_settled").unwrap();
    assert_eq!(unsettled_row["settle"], "h|t_settled");
    assert_eq!(p2["doneCount"], 3);

    // Expanding the Done fold reveals all collapsed Done/settled threads
    let open_done: HashSet<String> = [format!("proj-done:{key}")].into();
    let v3 = build(&s2, &rows2, &Value::Null, &ctx(&open_done));
    let p3 = &sec(&v3, "active")["rows"][0];
    assert_eq!(p3["doneOpen"], true);
    let mut done_titles = titles_of(&p3["done"]); done_titles.sort();
    assert_eq!(done_titles, ["T t_done_1d", "T t_done_3h", "T t_fail"]);
}

#[test] fn a_swarms_needs_you_row_says_what_happened_in_one_line_and_carries_the_actions_that_resolve_it() {
    let room = |state: &str, reason: &str| json!({"$":"RoomSet","id":"r1","name":"Web UI","members":"thread:a\nthread:b","kind":"swarm","project":"p1","state":state,"reason":reason,"at":NOW-30});
    let member = |t: &str, n: &str| set(&format!("room.member.r1.thread:{t}"), &json!({"name":n}).to_string(), NOW - 40);
    let row = |extra: Vec<Value>| { let mut e = vec![pc("p1", "P", "/n/p", 1), tc("a", "p1", 2), tc("b", "p1", 3), member("a", "opus"), member("b", "gemini")]; e.extend(extra);
        let s = st(&e); let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]); sec(&build(&s, &rows, &Value::Null, &ctx(&HashSet::new())), "needs")["rows"][0].clone() };
    let r = row(vec![room("paused", "idle")]);
    assert_eq!((r["say"].as_str(), r["need"]["line"].as_str()), (Some("Paused: all members idle 10 min"), Some("Paused: all members idle 10 min")), "{r}");
    assert_eq!(r["need"]["actions"], json!([{"label":"Resume","act":"resume","room":"h|r1","thread":""}]));
    let r = row(vec![room("paused", "budget"), set("room.need.r1", r#"{"for":"person","part":"tokens"}"#, NOW - 20)]);
    assert_eq!(r["say"], "Paused: budget used (tokens)"); assert_eq!(r["need"]["actions"][0]["act"], "raise");
    assert_eq!(row(vec![room("paused", "circular")])["need"]["actions"][0]["label"], "Read board");
    // a bot's swarm paused for its starter: not the person's
    let mut e = vec![pc("p1", "P", "/n/p", 1), tc("a", "p1", 2), tc("b", "p1", 3), room("paused", "idle"), set("room.need.r1", r#"{"for":"starter"}"#, NOW - 20)];
    let s = st(&e); let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    assert!(sec(&build(&s, &rows, &Value::Null, &ctx(&HashSet::new())), "needs").is_null(), "a routine pause of a bot's swarm reaches its starter only");
    // a member that failed on its sign-in: named, with Sign in and Move to Claude, even in a bot's swarm
    e[2] = json!({"$":"ThreadCreated","id":"b","project":"p1","title":"T b","env":"local","branch":"","worktree":"","provider":"antigravity","model":"","at":3});
    e.extend([member("b", "gemini"), turn("b", "failed", NOW - 10), set("room.need.r1", r#"{"for":"starter","failed":[{"thread":"b","cause":"sign-in","say":"You are not logged into Antigravity"}]}"#, NOW - 5)]);
    let s = st(&e); let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let r = sec(&build(&s, &rows, &Value::Null, &ctx(&HashSet::new())), "needs")["rows"][0].clone();
    assert_eq!((r["say"].as_str(), r["want"].as_str()), (Some("Member gemini failed: Gemini sign-in expired"), Some("sign-in")), "{r}");
    let labels: Vec<&str> = r["need"]["actions"].as_array().unwrap().iter().map(|a| a["label"].as_str().unwrap()).collect(); assert_eq!(labels, ["Sign in to Gemini", "Move to Claude"]);
    assert_eq!(r["need"]["actions"][0]["thread"], "h|b");
}

#[test] fn a_member_of_a_swarm_that_is_over_is_a_thread_again_and_its_open_ask_is_in_needs_you() {
    let room = |state: &str| json!({"$":"RoomSet","id":"r1","name":"Web UI","members":"thread:a\nthread:b","kind":"swarm","project":"p1","state":state,"reason":"","at":NOW-30});
    let s = st(&[pc("p1", "P", "/n/p", 1), tc("a", "p1", 2), tc("b", "p1", 3), room("done"), ask("q", "a", "approval")]);
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let n = sec(&build(&s, &rows, &Value::Null, &ctx(&HashSet::new())), "needs").clone();
    assert_eq!(n["count"], 1, "{n}"); assert_eq!(n["rows"][0]["kind"], Value::Null, "the thread itself, no swarm row: {n}");
    assert!(!crate::state::visible::swarm_member(&s, "a"));
    let live = st(&[pc("p1", "P", "/n/p", 1), tc("a", "p1", 2), tc("b", "p1", 3), room(""), ask("q", "a", "approval")]);
    assert!(crate::state::visible::swarm_member(&live, "a"), "a live swarm's member is its row's");
}

#[test] fn mailroom_runs_and_historical_bub_launch_threads_are_hidden_everywhere() {
    // Historical run* ("Bub: Launch: ...") and mailcoord-* threads in events.jsonl, with or without RunSet, plus mirrored and registry rows
    let mk_tc = |id: &str, proj: &str, title: &str, at: u64| json!({"$":"ThreadCreated","id":id,"project":proj,"title":title,"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":at});
    let s = st(&[
        pc("p1", "Backplane", "/n/bp", 1),
        mk_tc("t1", "p1", "User thread", NOW - 500),
        mk_tc("runner", "p1", "Test runner", NOW - 400), // normal id starting with "run" + letter: must NOT be hidden
        // Historical mailroom run with project="p1" and RunSet, currently running + has an open ask
        mk_tc("run1794092771-1", "p1", "Bub: Launch: Fix bug", NOW - 10),
        json!({"$":"RunSet","thread":"run1794092771-1","bot":"b1","conv":"c1","mail":"m1","at":NOW - 10}),
        turn("run1794092771-1", "running", NOW - 10),
        ask("a1", "run1794092771-1", "question"),
        // Historical mailroom run with project="p1" and NO RunSet (e.g. older log)
        mk_tc("run1794092771-2", "p1", "Bub: Launch: Old report", NOW - 5),
        // Private coordination lane (with project="" and with project="p1")
        mk_tc("mailcoord-b1-turn1", "p1", "Bub: private coordination", NOW - 4),
        mk_tc("mailcoord-b1-turn2", "", "Bub: private coordination", NOW - 3),
        ask("a2", "mailcoord-b1-turn2", "question"),
        // Show-all-threads mode ("Only threads that need attention" = off)
        set(ATTENTION, "off", NOW - 1),
    ]);
    let far_st = st(&[
        pc("L~p1", "Backplane", "/f/bp", 1),
        mk_tc("L~t2", "L~p1", "Remote user thread", NOW - 300),
        mk_tc("L~run1794092771-9", "L~p1", "Bub: Launch: Remote run", NOW - 2),
        mk_tc("L~mailcoord-b1-turn9", "L~p1", "Bub: private coordination", NOW - 1),
    ]);
    let reg = vec![RegProject {
        key: "desk/p1".into(), name: "Backplane".into(), origin: String::new(),
        machines: vec![RegMachine { machine: "offbox".into(), id: "p9".into(), folder: "/o/bp".into(), seen: NOW - 600 }],
        threads: vec![
            RegThread { machine: "offbox".into(), id: "offbox~t3".into(), title: "Offline user thread".into(), status: "idle".into(), activity: NOW - 600, pinned: false },
            RegThread { machine: "offbox".into(), id: "offbox~run1794092771-7".into(), title: "Bub: Launch: Offline run".into(), status: "running".into(), activity: NOW - 1, pinned: false },
        ],
    }];
    let origin = |id: &str| if id == "L~p1" { "desk/p1".to_string() } else { String::new() };
    let far = vec![("laptop".to_string(), &far_st)];
    let rows = merged_projects(&s, &far, &|_| false, &origin, "desk", &reg);
    let bp = rows.iter().find(|p| p.key == "desk/p1").unwrap();
    let thread_ids: Vec<&str> = bp.threads.iter().map(|t| t.id.as_ref()).collect();
    assert!(thread_ids.contains(&"t1") && thread_ids.contains(&"runner"), "normal threads kept: {thread_ids:?}");
    assert!(!thread_ids.iter().any(|id| id.contains("run1794") || id.contains("mailcoord-")), "no mailroom runs in merged project: {thread_ids:?}");
    assert_eq!(bp.last_activity, NOW - 300, "mailroom runs must not bump project last_activity");

    // Sidebar (with attention_only=off AND Needs you)
    let side = build(&s, &rows, &Value::Null, &ctx(&HashSet::new()));
    let side_str = side.to_string();
    assert!(!side_str.contains("Bub: Launch:") && !side_str.contains("mailcoord-"), "no mailroom runs in sidebar or Needs you: {side_str}");
    assert!(side_str.contains("User thread") && side_str.contains("Test runner"));

    // Project page (Running, Needs you, Recent, Done)
    let pg = page(&s, &rows, &bp.key, &ctx(&HashSet::new()), true);
    let pg_str = pg.to_string();
    assert!(!pg_str.contains("Bub: Launch:") && !pg_str.contains("mailcoord-"), "no mailroom runs on project page: {pg_str}");
    assert!(pg_str.contains("User thread") && pg_str.contains("Test runner"));

    // Ctrl+K command palette
    let jmp = jump(&s, &rows, &ctx(&HashSet::new()));
    let jmp_str = jmp.to_string();
    assert!(!jmp_str.contains("Bub: Launch:") && !jmp_str.contains("mailcoord-"), "no mailroom runs in Ctrl+K: {jmp_str}");
    assert!(jmp_str.contains("User thread") && jmp_str.contains("Test runner"));
}

// ---- the machine switcher ----------------------------------------------------------------------------------------------------------
/// A machine picked in the switcher shows its projects and its threads alone, in every section; "@here" this machine's.
#[test] fn a_machine_picked_shows_its_own_work_in_every_section() {
    let here = st(&[pc("p1", "Shared", "/w/shared", NOW - DAY), tc("t1", "p1", NOW - 60), turn("t1", "running", NOW - 60), ask("q1", "t1", "approval"),
        pc("p2", "Only here", "/w/only", NOW - DAY), tc("t2", "p2", NOW - 50), turn("t2", "completed", NOW - 50)]);
    let far_st = st(&[pc("L~p1", "Shared", "/w/shared", NOW - DAY), tc("L~t9", "L~p1", NOW - 40), turn("L~t9", "running", NOW - 40),
        pc("L~p5", "Only there", "/w/there", NOW - DAY), tc("L~t5", "L~p5", NOW - 30), turn("L~t5", "completed", NOW - 30)]);
    let far = vec![("alex-cloud-hub".to_string(), &far_st)];
    let origin = |id: &str| if id == "L~p1" { "desk/p1".to_string() } else { String::new() };
    let rows = merged_projects(&here, &far, &|_| false, &origin, "desk", &[]);
    let open: HashSet<String> = ["sec:recent", "sec:all", "sec:quiet"].iter().map(|s| s.to_string()).collect();
    let show = |pick: &str| build_picked(&here, &rows, &Value::Null, &ctx(&open), pick);
    let has = |v: &Value, ids: &[&str]| -> Vec<bool> { let s = v.to_string(); ids.iter().map(|i| s.contains(&format!("|{i}\"")) || s.contains(&format!("\"id\":\"{i}\""))).collect() };
    let ids = ["t1", "t2", "L~t9", "L~t5"];
    let (h, f) = (show("@here"), show("alex-cloud-hub"));
    assert_eq!(has(&h, &ids), [true, true, false, false], "{h}"); assert_eq!(has(&f, &ids), [false, false, true, true], "{f}");
    let titles = |v: &Value| v.as_array().unwrap().iter().filter(|s| s["kind"] == "projects").flat_map(|s| s["rows"].as_array().unwrap()).map(|r| r["title"].as_str().unwrap().to_string()).collect::<HashSet<_>>();
    assert_eq!(titles(&h), HashSet::from(["Shared".to_string(), "Only here".into()])); assert_eq!(titles(&f), HashSet::from(["Shared".to_string(), "Only there".into()]));
    let marks = |v: &Value| v.as_array().unwrap().iter().filter(|s| s["kind"] == "projects").flat_map(|s| s["rows"].as_array().unwrap()).filter(|r| r["mark"].is_object() && r["title"] == "Only there").count();
    assert_eq!(marks(&f), 0, "one machine picked: its rows do not repeat it");
    let all = build(&here, &rows, &Value::Null, &ctx(&open));
    for r in all.as_array().unwrap().iter().filter(|s| s["kind"] == "projects").flat_map(|s| s["rows"].as_array().unwrap()) {
        let quiet = r["threads"].as_array().map_or(true, Vec::is_empty);
        assert_eq!(r["mark"]["name"].as_str(), (r["title"] == "Only there" && quiet).then_some("alex-cloud-hub"), "a project on one other machine alone says which, once: {r}");
    }
    for v in [&h, &f] { for s in v.as_array().unwrap().iter().filter(|s| s["kind"] == "threads") { assert!(s["count"].as_u64() >= Some(s["rows"].as_array().map_or(0, Vec::len) as u64), "a count no smaller than its rows: {s}") } }
    assert!(!f.to_string().contains("\"q1\""), "this machine's asks are not that one's");
}

// ---- the bench: Recent holds the projects the person was in last, the rest fold into All projects ----------------------------------
#[test] fn recent_holds_the_last_visited_projects_and_the_rest_fold_into_all_projects() {
    // twelve projects, each with one finished thread, the higher the number the newer its activity
    let mut evs = vec![]; for i in 0..12u64 { let (p, t) = (format!("q{i:02}"), format!("u{i:02}")); evs.push(pc(&p, &format!("N{i:02}"), &format!("/n/q{i:02}"), NOW - 5 * DAY)); evs.push(tc(&t, &p, NOW - 4 * DAY + i)); evs.push(turn(&t, "completed", NOW - 4 * DAY + i)); }
    let s = st(&evs); let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let v = build(&s, &rows, &Value::Null, &ctx(&HashSet::new()));
    assert_eq!(ids(&v), ["active", "all"]); assert_eq!(sec(&v, "active")["title"], "Recent");
    assert_eq!(titles(sec(&v, "active")), ["N04", "N05", "N06", "N07", "N08", "N09", "N10", "N11"], "never visited: the BENCH newest by activity; on the bench by name, so no row moves as the person goes between them");
    assert_eq!((sec(&v, "all")["count"].as_u64(), sec(&v, "all")["open"].as_bool(), sec(&v, "all")["rows"].as_array().unwrap().len()), (Some(4), Some(false), 0), "the rest: one folded line");
    // opened: by name
    let open: HashSet<String> = ["sec:all".to_string()].into();
    assert_eq!(titles(sec(&build(&s, &rows, &Value::Null, &ctx(&open)), "all")), ["N00", "N01", "N02", "N03"]);
    assert_eq!(act(&s, &rows, "side-section", "sec:all", &json!({}), NOW).unwrap().open_toggle.as_deref(), Some("sec:all"));
    // a visit (its page opened, or a thread of it) brings an old one to the top, whatever the agents did since
    let key = rows.iter().find(|p| p.name == "N01").unwrap().key.clone();
    let a = act(&s, &rows, "project-page", &key, &json!({}), NOW).unwrap(); assert_eq!(a.sets, vec![("sidebar.visit.q01".to_string(), NOW.to_string())]);
    let mut s2 = st(&evs); s2.apply(&set("sidebar.visit.q01", &NOW.to_string(), NOW));
    let rows2 = merged_projects(&s2, &[], &|_| false, &|_| String::new(), "desk", &[]);
    assert_eq!(titles(sec(&build(&s2, &rows2, &Value::Null, &ctx(&HashSet::new())), "active")), ["N01", "N05", "N06", "N07", "N08", "N09", "N10", "N11"], "it took the oldest one's place");
    assert!(act(&s2, &rows2, "project-page", &key, &json!({}), NOW + 60).unwrap().sets.is_empty(), "at most one visit line in ten minutes");
    assert_eq!(crate::state::visible::visit(&s2, "u02", NOW)[0]["key"], "sidebar.visit.q02"); assert!(crate::state::visible::visit(&s2, "u01", NOW + 60).is_empty());
    // the open thread's project is on the bench, wherever it was
    let none = HashSet::new(); let c = Ctx { selected: "u00", ..ctx(&none) };
    assert_eq!(titles(sec(&build(&s, &rows, &Value::Null, &c), "active")), ["N00", "N05", "N06", "N07", "N08", "N09", "N10", "N11"]);
    // a search lists every hit: All projects opens by itself
    let c = Ctx { query: "N02", ..ctx(&none) }; let v = build(&s, &rows, &Value::Null, &c);
    assert_eq!(titles(sec(&v, "active")), ["N02"]);
}

// ---- status labels and snoozing (the person, 2026-11-23) ----------------------------------------------------------------------------------
#[test] fn a_row_says_its_status_in_a_word_and_a_snoozed_thread_waits_in_its_own_fold() {
    assert_eq!([badge("needs", "approval"), badge("needs", "question"), badge("needs", "sign-in"), badge("failed", "failed"), badge("cut", "stopped"), badge("running", ""), badge("monitoring", ""), badge("done", ""), badge("idle", "")],
        [("Approve", "bad"), ("Input", "bad"), ("Sign in", "bad"), ("Failed", "bad"), ("Stopped", "bad"), ("Working", "run"), ("Background", "wait"), ("Done", "ok"), ("", "")]);
    assert_eq!(badge("limit", ""), ("Limit", "wait"), "Waiting is the world's move, never a thread's label");
    let snz = |id: &str, until: u64| json!({"$":"ThreadSnoozed","id":id,"until":until,"at":NOW-5});
    let evs = vec![tc("t2", "p1", NOW - 80), tc("t3", "p1", NOW - 70), turn("t1", "failed", NOW - 60), turn("t2", "running", NOW - 50), ask("q3", "t3", "question")];
    let view = |s: &State, open: &HashSet<String>| { let rows = merged_projects(s, &[], &|_| false, &|_| String::new(), "desk", &[]); build(s, &rows, &Value::Null, &ctx(open)) };
    let none = HashSet::new(); let v = view(&one(&evs), &none);
    assert_eq!(ids(&v), ["needs", "running", "active"]);
    let n = &sec(&v, "needs")["rows"]; assert_eq!((n[0]["label"].as_str(), n[0]["tone"].as_str()), (Some("Input"), Some("bad"))); assert_eq!((n[1]["label"].as_str(), n[1]["settle"].as_str()), (Some("Failed"), Some("h|t1")));
    assert_eq!(n[0]["snooze"], json!([]), "an open ask is answered, not snoozed"); assert_eq!(n[1]["snooze"][0], json!({"label":"1 hour","value":"h|t1|1h"}));
    let r = &sec(&v, "running")["rows"][0]; assert_eq!((r["label"].as_str(), r["tone"].as_str(), r["snooze"].as_array().map(Vec::len)), (Some("Working"), Some("run"), Some(3)));
    // snoozed: the stop and the running one leave their lists for one folded line; the ask stays whatever its snooze
    let mut e2 = evs.clone(); e2.extend([snz("t1", NOW + 3600), snz("t2", NOW + 7200), snz("t3", NOW + 3600)]);
    let s2 = one(&e2); let v = view(&s2, &none);
    assert_eq!(ids(&v), ["needs", "waiting", "active"]); assert_eq!(titles(sec(&v, "needs")), ["T t3"]);
    let z = sec(&v, "waiting"); assert_eq!((z["count"].as_u64(), z["fold"].as_bool(), z["open"].as_bool(), z["rows"].as_array().map(Vec::len)), (Some(2), Some(true), Some(true), Some(2)), "Waiting is open until the person shuts it");
    let shut: HashSet<String> = ["sec:waiting.shut".to_string()].into(); let z2 = view(&s2, &shut); assert_eq!(sec(&z2, "waiting")["rows"].as_array().map(Vec::len), Some(0));
    let p = &sec(&v, "active")["rows"][0]; assert_eq!((p["running"].as_u64(), p["needsCount"].as_u64()), (Some(0), Some(1)), "a snoozed thread is not counted on its project");
    let z = sec(&v, "waiting");
    assert_eq!(titles(z), ["T t1", "T t2"], "soonest to wake first"); assert_eq!((z["rows"][0]["wake"].as_str(), z["rows"][0]["ago"].as_str()), (Some("h|t1|off"), Some("1h")));
    // its time passed: back where it was
    let mut e3 = evs.clone(); e3.push(snz("t1", NOW - 1)); assert_eq!(ids(&view(&one(&e3), &none)), ["needs", "running", "active"]);
}

#[test] fn collapsed_stale_and_settled_swarms_respect_sidebar_visibility_and_stay_in_history() {
    let room = |id: &str, state: &str, reason: &str, at: u64| json!({"$":"RoomSet","id":id,"name":format!("Swarm {id}"),"members":"thread:a\nthread:b","kind":"swarm","project":"p1","state":state,"reason":reason,"at":at});
    // 1. Collapsed project + 0-working idle swarm (even when attention_only is off): hidden from sidebar, running==0, needsCount==0
    let mut evs = vec![
        pc("p1", "Backplane", "/n/bp", NOW - 100),
        tc("a", "p1", NOW - 40), tc("b", "p1", NOW - 35),
        set(ATTENTION, "off", NOW - 10),
        room("r_idle", "", "", NOW - 30),
    ];
    let s_tmp = st(&evs);
    let key = merged_projects(&s_tmp, &[], &|_| false, &|_| String::new(), "desk", &[])[0].key.clone();
    evs.push(set(&format!("sidebar.fold.{key}"), &(NOW - 5).to_string(), NOW - 5));
    let s = st(&evs);
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let v = build(&s, &rows, &Value::Null, &ctx(&HashSet::new()));
    let bp = &sec(&v, "active")["rows"][0];
    assert_eq!(bp["folded"], true);
    assert!(bp["swarms"].as_array().unwrap().is_empty(), "collapsed project hides 0-working idle swarm: {bp}");
    assert_eq!((bp["running"].as_u64(), bp["needsCount"].as_u64()), (Some(0), Some(0)));
    assert!(sec(&v, "running").is_null() && sec(&v, "needs").is_null());

    // 2. Collapsed project + working > 0 swarm: shown under collapsed project and counted as running
    let mut evs_work = evs.clone();
    evs_work.push(turn("a", "running", NOW - 1));
    let s_work = st(&evs_work);
    let rows_work = merged_projects(&s_work, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let v_work = build(&s_work, &rows_work, &Value::Null, &ctx(&HashSet::new()));
    let bp_work = &sec(&v_work, "active")["rows"][0];
    assert_eq!(bp_work["swarms"].as_array().unwrap().len(), 1);
    assert!(bp_work["running"].as_u64().unwrap() >= 1);

    // 3. Collapsed project + needs swarm (open approval on a member): shown in Needs you and needsCount==1
    let mut evs_ask = evs.clone();
    evs_ask.push(ask("q1", "a", "approval"));
    let s_ask = st(&evs_ask);
    let rows_ask = merged_projects(&s_ask, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let v_ask = build(&s_ask, &rows_ask, &Value::Null, &ctx(&HashSet::new()));
    assert_eq!(sec(&v_ask, "needs")["rows"][0]["nav"], "@room:r_idle");
    assert_eq!(sec(&v_ask, "active")["rows"][0]["needsCount"], 1);

    // 4. Stale (> 24h) 0-working swarm: hidden from sidebar even when expanded, NOT in Running/Needs you, still in Project Page Recent and Ctrl+K
    let stale_at = NOW - crate::sidebar::SWARM_STALE - 60;
    let s_stale = st(&[
        pc("p1", "Backplane", "/n/bp", NOW - 100),
        tc("a", "p1", NOW - 40), tc("b", "p1", NOW - 35),
        set(ATTENTION, "off", NOW - 10),
        room("r_old", "", "", stale_at),
    ]);
    let rows_stale = merged_projects(&s_stale, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let v_stale = build(&s_stale, &rows_stale, &Value::Null, &ctx(&HashSet::new()));
    let bp_stale = &sec(&v_stale, "active")["rows"][0];
    assert!(bp_stale["swarms"].as_array().unwrap().is_empty(), "stale 0-working swarm hidden even when expanded");
    assert!(sec(&v_stale, "running").is_null() && sec(&v_stale, "needs").is_null());
    let pg_stale = page(&s_stale, &rows_stale, &rows_stale[0].key, &ctx(&HashSet::new()), true);
    assert!(titles(&pg_stale["sections"][2]).contains(&"Swarm r_old".to_string()), "stale live swarm remains on Project Page Recent: {:?}", pg_stale["sections"][2]);
    assert!(jump(&s_stale, &rows_stale, &ctx(&HashSet::new())).as_array().unwrap().iter().any(|x| x["kind"] == "swarm" && x["value"] == "h|r_old"));

    // 5. swarm-settle action dismisses paused/idle swarm to Project Page Done and keeps it in Ctrl+K; newer post resurfaces it
    let mut paused_evs = vec![
        pc("p1", "Backplane", "/n/bp", NOW - 100),
        tc("a", "p1", NOW - 40), tc("b", "p1", NOW - 35),
        set(ATTENTION, "off", NOW - 10),
        room("r_pause", "paused", "circular", NOW - 30),
    ];
    let s_paused = st(&paused_evs);
    let rows_paused = merged_projects(&s_paused, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let a = act(&s_paused, &rows_paused, "swarm-settle", "h|r_pause", &json!({}), NOW).unwrap();
    assert_eq!(a.sets, vec![("sidebar.swarm.settled.r_pause".to_string(), NOW.to_string())]);
    for (k, val) in &a.sets { paused_evs.push(set(k, val, NOW)); }
    let s_settled = st(&paused_evs);
    let rows_settled = merged_projects(&s_settled, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let v_settled = build(&s_settled, &rows_settled, &Value::Null, &ctx(&HashSet::new()));
    assert!(sec(&v_settled, "needs").is_null(), "settled swarm leaves Needs you");
    assert!(sec(&v_settled, "active")["rows"][0]["swarms"].as_array().unwrap().is_empty());
    let pg_settled = page(&s_settled, &rows_settled, &rows_settled[0].key, &ctx(&HashSet::new()), true);
    assert_eq!(titles(&pg_settled["sections"][3]), ["Swarm r_pause"], "settled swarm moves to Project Page Done");
    assert!(jump(&s_settled, &rows_settled, &ctx(&HashSet::new())).as_array().unwrap().iter().any(|x| x["kind"] == "swarm" && x["value"] == "h|r_pause"));
    // Newer post after settle brings it back
    paused_evs.push(json!({"$":"RoomPosted","id":"p2","room":"r_pause","from":"opus","text":"new","hop":1,"at":NOW + 10}));
    let s_resurf = st(&paused_evs);
    let rows_resurf = merged_projects(&s_resurf, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let v_resurf = build(&s_resurf, &rows_resurf, &Value::Null, &ctx(&HashSet::new()));
    assert_eq!(sec(&v_resurf, "needs")["rows"][0]["nav"], "@room:r_pause");

    // 6. Finished (done / stopped) swarm is hidden from sidebar and appears in Project Page Done and Ctrl+K
    let s_done = st(&[
        pc("p1", "Backplane", "/n/bp", NOW - 100),
        tc("a", "p1", NOW - 40), tc("b", "p1", NOW - 35),
        set(ATTENTION, "off", NOW - 10),
        room("r_done", "done", "", NOW - 20),
        room("r_stop", "stopped", "person", NOW - 25),
    ]);
    let rows_done = merged_projects(&s_done, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let v_done = build(&s_done, &rows_done, &Value::Null, &ctx(&HashSet::new()));
    assert!(sec(&v_done, "active")["rows"][0]["swarms"].as_array().unwrap().is_empty());
    let pg_done = page(&s_done, &rows_done, &rows_done[0].key, &ctx(&HashSet::new()), true);
    let done_titles = titles(&pg_done["sections"][3]);
    assert!(done_titles.contains(&"Swarm r_done".to_string()) && done_titles.contains(&"Swarm r_stop".to_string()), "{done_titles:?}");
    let jmp = jump(&s_done, &rows_done, &ctx(&HashSet::new()));
    assert!(jmp.as_array().unwrap().iter().any(|x| x["kind"] == "swarm" && x["value"] == "h|r_done"));
    assert!(jmp.as_array().unwrap().iter().any(|x| x["kind"] == "swarm" && x["value"] == "h|r_stop"));
}

#[test] fn quick_chats_appear_in_chats_section_and_jump_and_offer_move_to_project() {
    let base = vec![
        pc("p1", "Beta", "/nowhere/beta", NOW - 200),
        pc("p2", "Alpha", "/nowhere/alpha", NOW - 190),
    ];
    let p2_key = merged_projects(&st(&base), &[], &|_| false, &|_| String::new(), "desk", &[])
        .into_iter().find(|r| r.name == "Alpha").unwrap().key;
    let mut evs = base;
    evs.extend([
        set(&format!("sidebar.pin.{p2_key}"), &NOW.to_string(), NOW - 185),
        tc("t1", "p1", NOW - 180),
        turn("t1", "failed", NOW - 160), json!({"$":"ThreadSnoozed","id":"t1","until":NOW + 3600,"at":NOW - 150}),
        tc("c1", "chats", NOW - 100),
        tc("c2", "chats", NOW - 90),
        tc("c3", "chats", NOW - 80), json!({"$":"ThreadSettled","id":"c3","manual":true,"at":NOW - 70}),
    ]);
    let s = st(&evs);
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let none = HashSet::new();
    let v = build(&s, &rows, &Value::Null, &ctx(&none));
    // chats appears before pinned; what is snoozed waits in Waiting, above the bench
    assert_eq!(ids(&v), ["waiting", "chats", "pinned", "active"]);
    let cs = sec(&v, "chats");
    assert_eq!((cs["kind"].as_str(), cs["title"].as_str(), cs["count"].as_u64()), (Some("threads"), Some("Chats"), Some(2)));
    assert_eq!(titles(cs), ["T c2", "T c1"]);
    let r = &cs["rows"][1];
    assert_eq!((r["project"].as_str(), r["projectKey"].as_str(), r["chat"].as_bool(), r["canChild"].as_bool()),
        (Some("Chats"), Some(""), Some(true), Some(false)));
    let mv = r["menu"].as_array().unwrap().iter().find(|m| m["id"] == "move").expect("move menu item");
    assert_eq!(mv["label"], "Move to project\u{2026}");
    assert_eq!(mv["sub"][0]["label"], "Alpha");
    assert_eq!(mv["sub"][0]["action"], "row-move-project");
    assert_eq!(mv["sub"][0]["value"], "h|c1\u{1f}p2");
    assert_eq!(mv["sub"][1]["label"], "Beta");
    // selected settled chat shows up; query filters chats by title
    let v_sel = build(&s, &rows, &Value::Null, &Ctx { selected: "c3", ..ctx(&none) });
    assert_eq!(titles(sec(&v_sel, "chats")), ["T c3", "T c2", "T c1"]);
    let v_q = build(&s, &rows, &Value::Null, &Ctx { query: "c1", ..ctx(&none) });
    assert_eq!(titles(sec(&v_q, "chats")), ["T c1"]);
    // jump includes settled quick chats too with place "Chats"
    let jmp = jump(&s, &rows, &ctx(&none));
    let j_c3 = jmp.as_array().unwrap().iter().find(|x| x["value"] == "h|c3").expect("settled chat in jump");
    assert_eq!((j_c3["place"].as_str(), j_c3["chat"].as_bool()), (Some("Chats"), Some(true)));
    // when no unsettled/selected chat remains, section is omitted
    let s_settled = st(&[pc("p1", "Beta", "/nowhere/beta", NOW - 200), tc("c3", "chats", NOW - 80), json!({"$":"ThreadSettled","id":"c3","manual":true,"at":NOW - 70})]);
    let rows_settled = merged_projects(&s_settled, &[], &|_| false, &|_| String::new(), "desk", &[]);
    assert!(sec(&build(&s_settled, &rows_settled, &Value::Null, &ctx(&none)), "chats").is_null());
}

#[test] fn task_folders_crud_filing_attention_and_stale_guards() {
    let mut s = st(&[
        pc("p1", "Alpha", "/nowhere/alpha", NOW - 500),
        pc("p2", "Beta", "/nowhere/beta", NOW - 500),
        tc("t1", "p1", NOW - 400),
        tc("t2", "p1", NOW - 300),
        json!({"$":"ThreadSettled","id":"t2","manual":true,"at":NOW - 250}),
        tc("t3", "p1", NOW - 200),
        json!({"$":"ThreadPinned","id":"t3","pinned":true,"at":NOW - 190}),
        tc("t4", "p2", NOW - 100),
    ]);
    let (key1, key2) = {
        let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
        (rows.iter().find(|p| p.name == "Alpha").unwrap().key.clone(), rows.iter().find(|p| p.name == "Beta").unwrap().key.clone())
    };
    let do_act = |s: &State, action: &str, value: &str| {
        let rows = merged_projects(s, &[], &|_| false, &|_| String::new(), "desk", &[]);
        act(s, &rows, action, value, &json!({}), NOW)
    };
    // 1. Create folder (blank title -> "New folder"), plus a named folder with >40 chars truncated
    let a0 = do_act(&s, "folder-new", &format!("{key1}\u{1f}   ")).unwrap();
    for (k, v) in &a0.sets { s.apply(&set(k, v, NOW)); }
    let f_list = folders_of(&s, &key1);
    assert_eq!(f_list.len(), 1);
    assert_eq!(f_list[0].title, "New folder");
    let fid1 = f_list[0].id.clone();

    let long = "A".repeat(60);
    let a1 = do_act(&s, "folder-new", &format!("{key1}\u{1f}  {long}  ")).unwrap();
    for (k, v) in &a1.sets { s.apply(&set(k, v, NOW)); }
    let f_list = folders_of(&s, &key1);
    assert_eq!(f_list.len(), 2);
    assert_eq!(f_list[1].title.chars().count(), 40);
    let fid2 = f_list[1].id.clone();
    assert_ne!(fid1, fid2, "same-second folder creations get unique ids");

    // 2. Rename folder (blank = no-op; valid trims & caps)
    let noop = do_act(&s, "folder-rename", &format!("{fid1}\u{1f}   ")).unwrap();
    assert!(noop.sets.is_empty(), "blank rename is a no-op");
    let ren = do_act(&s, "folder-rename", &format!("{fid1}\u{1f}  Bring-up  ")).unwrap();
    for (k, v) in &ren.sets { s.apply(&set(k, v, NOW)); }
    assert_eq!(folder_get(&s, &fid1).unwrap().title, "Bring-up");

    // 3. File active t1 and settled t2 into fid1; pinned t3 and cross-project t4 are refused
    let f1 = do_act(&s, "thread-file", &format!("h|t1\u{1f}{fid1}")).unwrap();
    for (k, v) in &f1.sets { s.apply(&set(k, v, NOW)); }
    let f2 = do_act(&s, "thread-file", &format!("t2\u{1f}{fid1}")).unwrap();
    for (k, v) in &f2.sets { s.apply(&set(k, v, NOW)); }
    assert!(do_act(&s, "thread-file", &format!("t3\u{1f}{fid1}")).is_none(), "pinned thread cannot be filed");
    assert!(do_act(&s, "thread-file", &format!("t4\u{1f}{fid1}")).is_none(), "cross-project filing is refused");

    // 4. In default attention-only mode, open folder lists ALL its filed threads (active + settled/faded) and count == threads.len()
    let none = HashSet::new();
    {
        let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
        let v = build(&s, &rows, &Value::Null, &ctx(&none));
        let p1 = sec(&v, "active")["rows"].as_array().unwrap().iter().find(|r| r["title"] == "Alpha").unwrap();
        let folders = p1["folders"].as_array().expect("folders present in attention-only mode");
        assert_eq!(folders.len(), 2);
        assert_eq!((folders[0]["title"].as_str(), folders[0]["count"].as_u64(), folders[0]["open"].as_bool()), (Some("Bring-up"), Some(2), Some(true)));
        let f_threads = folders[0]["threads"].as_array().unwrap();
        assert_eq!(f_threads.len(), 2);
        assert_eq!(f_threads[0]["id"], "h|t1");
        assert_eq!(f_threads[0]["folder"], fid1);
        assert_eq!(f_threads[1]["id"], "h|t2");
        assert_eq!(f_threads[1]["faded"], true, "settled thread inside folder renders faded");
        // thread menu has Move to folder… and Remove from folder
        let t1_menu = f_threads[0]["menu"].as_array().unwrap();
        assert!(t1_menu.iter().any(|m| m["id"] == "file" && m["sub"].as_array().unwrap().len() == 2));
        assert!(t1_menu.iter().any(|m| m["id"] == "unfile" && m["action"] == "thread-file" && m["value"] == "h|t1\u{1f}"));
        // loose threads do not duplicate filed threads, while pinned t3 stays at top
        let loose: Vec<&str> = p1["threads"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap()).collect();
        assert_eq!(loose, ["h|t3"]);
    }

    // 5. Collapse folder -> threads empty, count stays 2; selecting t2 inside collapsed folder keeps open: false (chevron-right) and exposes only the selected row
    let fold = do_act(&s, "folder-fold", &fid1).unwrap();
    for (k, v) in &fold.sets { s.apply(&set(k, v, NOW)); }
    {
        let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
        let v_col = build(&s, &rows, &Value::Null, &ctx(&none));
        let f0_col = &sec(&v_col, "active")["rows"].as_array().unwrap().iter().find(|r| r["title"] == "Alpha").unwrap()["folders"][0];
        assert_eq!((f0_col["open"].as_bool(), f0_col["count"].as_u64(), f0_col["threads"].as_array().unwrap().len()), (Some(false), Some(2), 0));
        let v_sel = build(&s, &rows, &Value::Null, &Ctx { selected: "t2", ..ctx(&none) });
        let f0_sel = &sec(&v_sel, "active")["rows"].as_array().unwrap().iter().find(|r| r["title"] == "Alpha").unwrap()["folders"][0];
        assert_eq!((f0_sel["open"].as_bool(), f0_sel["count"].as_u64(), f0_sel["threads"].as_array().unwrap().len()), (Some(false), Some(2), 1));
        assert_eq!(f0_sel["threads"][0]["id"], "h|t2");
    }

    // 6. Filing into a collapsed folder auto-opens it
    let refile = do_act(&s, "thread-file", &format!("t1\u{1f}{fid1}")).unwrap();
    assert!(refile.sets.contains(&(format!("{FOLDER_FOLD}{fid1}"), String::new())), "drop onto collapsed folder auto-opens it");
    for (k, v) in &refile.sets { s.apply(&set(k, v, NOW)); }
    assert_eq!(folder_folded_at(&s, &fid1), 0);

    // 7. Stale filings: mismatched project key is ignored; deleting folder clears def/name/fold/of.* and returns threads to top-level
    s.apply(&set(&format!("{FOLDER_OF}t4"), &fid1, NOW));
    assert_eq!(thread_folder(&s, "t4", &key2), "", "folder from another project is ignored");
    assert_eq!(thread_folder(&s, "t1", &key1), fid1);

    let del = do_act(&s, "folder-delete", &fid1).unwrap();
    for (k, v) in &del.sets { s.apply(&set(k, v, NOW)); }
    assert!(folder_get(&s, &fid1).is_none());
    assert_eq!(thread_folder(&s, "t1", &key1), "");
    assert_eq!(thread_folder(&s, "t2", &key1), "");
    assert!(!s.threads["t1"].deleted && !s.threads["t2"].deleted, "deleting folder never deletes threads");

    // 8. Prefix safety: sidebar.fold. does not swallow sidebar.folder.*, and lean_keeps / settings_sync cover folder keys
    assert!(!"sidebar.folder.def.f1".starts_with("sidebar.fold."));
    assert!(crate::state::fam::policy::lean_keeps("sidebar.folder.def.f1"));
    assert!(crate::state::fam::policy::lean_keeps("sidebar.folder.name.f1"));
    assert!(crate::state::fam::policy::lean_keeps("sidebar.folder.of.t1"));
    assert!(crate::state::fam::policy::lean_keeps("sidebar.folder.fold.f1"));
    assert!(crate::net::settings_sync::is_shared("sidebar.folder.def.f1"));
    assert!(crate::net::settings_sync::is_shared("sidebar.folder.name.f1"));
    assert!(crate::net::settings_sync::is_shared("sidebar.folder.fold.f1"));
    assert!(!crate::net::settings_sync::is_shared("sidebar.folder.of.t1"), "per-machine thread ids do not sync");
}

// ---- a project's lifecycle: waiting on the world, age, ready to settle (2026-12-03) --------------------------------------------------------
fn life_world() -> State {
    st(&[pc("pb", "Board", "/w/hw/board", NOW - 40 * DAY), tc("tb", "pb", NOW - 9 * DAY), turn("tb", "completed", NOW - 9 * DAY),
         pc("pp", "Printed", "/w/hw/printed", NOW - 40 * DAY), tc("tp", "pp", NOW - 2 * DAY), turn("tp", "completed", NOW - 2 * DAY),
         pc("po", "Old", "/w/sw/old", NOW - 40 * DAY), tc("to", "po", NOW - 10 * DAY), turn("to", "completed", NOW - 10 * DAY),
         pc("pn", "New", "/w/sw/new", NOW - 40 * DAY), tc("tn", "pn", NOW - 3600), turn("tn", "completed", NOW - 3600),
         set("sidebar.looked.since", "1", 1)])
}
fn rows_of(s: &State) -> Vec<MergedProject<'_>> { merged_projects(s, &[], &|_| false, &|_| String::new(), "desk", &[]) }
fn sets_of(s: &State, action: &str, value: &str, now: u64) -> Option<Vec<(String, String)>> { act(s, &rows_of(s), action, value, &json!({}), now).map(|a| a.sets) }
fn view_at(s: &State, open: &HashSet<String>, now: u64) -> Value { build(s, &rows_of(s), &Value::Null, &Ctx { now, ..ctx(open) }) }
fn keys_of(s: &State, names: &[&str]) -> Vec<String> { let r = rows_of(s); names.iter().map(|n| key_of(&r, n)).collect() }
fn key_of(rows: &[MergedProject], name: &str) -> String { rows.iter().find(|p| p.name == name).unwrap().key.clone() }
fn apply_sets(s: &mut State, sets: &[(String, String)]) { for (k, v) in sets { assert!(s.apply(&set(k, v, NOW))); } }
#[test] fn spans_ages_and_waits_read_and_write() {
    assert_eq!([span(3600), span(DAY), span(13 * DAY), span(14 * DAY), span(69 * DAY), span(70 * DAY), span(400 * DAY)], ["1d", "1d", "13d", "2w", "9w", "2mo", "13mo"]);
    assert_eq!([age(NOW, NOW - 3600), age(NOW, NOW - 2 * DAY), age(NOW, NOW - 3 * DAY), age(NOW, NOW - 35 * DAY), age(NOW, 0)], ["", "2d", "3d", "5w", ""], "an age is said from a day on: every project with nothing live says how long, with no tagging");
    let w = wait_parse("fab|100|200").unwrap(); assert_eq!((w.on, w.since, w.until, w.tag(), w.asks()), ("fab", 100, 200, "Fab", "Boards arrived?"));
    assert!(wait_parse("").is_none() && wait_parse("nonsense|1|2").is_none() && wait_parse("fab|x|2").is_none() && wait_parse("fab|1").is_none());
    let w = Wait { on: "parts", since: NOW - 4 * DAY, until: NOW + 3 * DAY + 60 };
    assert_eq!((w.when(NOW), w.when(NOW + 3 * DAY), w.when(NOW + 4 * DAY), w.due(NOW), w.due(NOW + 4 * DAY)), ("in 3d".into(), "today".into(), "due".into(), false, true));
    assert_eq!(Wait { on: "other", since: 1, until: 0 }.when(NOW), "", "a wait with no date never asks");
}
#[test] fn a_project_that_waits_on_the_world_is_in_waiting_and_asks_when_it_is_due() {
    let mut s = life_world(); let k = keys_of(&s, &["Board", "Printed"]); let (kb, kp) = (k[0].clone(), k[1].clone());
    // its menu: Waiting on, with every kind
    let none = HashSet::new(); let v = view_at(&s, &none, NOW);
    assert!(sec(&v, "waiting").is_null(), "nothing waits: no section");
    let all_rows = |v: &Value| -> Vec<Value> { v.as_array().unwrap().iter().filter(|x| x["kind"] == "projects" || x["kind"] == "waiting").flat_map(|x| x["rows"].as_array().cloned().unwrap_or_default()).collect() };
    let board = all_rows(&v).into_iter().find(|r| r["title"] == "Board").unwrap();
    let m = board["menu"].as_array().unwrap().iter().find(|i| i["id"] == "wait").unwrap().clone();
    assert_eq!(m["sub"].as_array().unwrap().iter().map(|i| i["label"].as_str().unwrap()).collect::<Vec<_>>(), ["Fab", "Parts", "Print", "Review", "Bench", "Something else"]);
    assert_eq!((m["sub"][0]["action"].as_str(), m["sub"][0]["value"].as_str()), (Some("project-wait"), Some(format!("{kb}\u{1f}fab").as_str())));
    // Waiting on Fab: asks in a week; a print: tomorrow
    let a = sets_of(&s, "project-wait", &format!("{kb}\u{1f}fab"), NOW).unwrap();
    assert_eq!(a[0], (format!("sidebar.wait.{kb}"), format!("fab|{NOW}|{}", NOW + 7 * DAY)));
    apply_sets(&mut s, &a);
    let a = sets_of(&s, "project-wait", &format!("{kp}\u{1f}print"), NOW).unwrap(); apply_sets(&mut s, &a);
    assert!(sets_of(&s, "project-wait", &format!("{kb}\u{1f}nonsense"), NOW).is_none() && sets_of(&s, "project-wait", "nope\u{1f}fab", NOW).is_none());
    let v = view_at(&s, &none, NOW);
    let w = sec(&v, "waiting");
    assert_eq!(titles(w), ["Printed", "Board"], "the soonest to ask first");
    assert_eq!((w["kind"].as_str(), w["count"].as_u64(), w["open"].as_bool(), w["summary"].as_str()), (Some("waiting"), Some(2), Some(true), Some("Printed \u{b7} in 1d")));
    let b = &w["rows"][1];
    assert_eq!((b["kind"].as_str(), b["waitTag"].as_str(), b["waitWhen"].as_str(), b["waitOver"].as_bool(), b["age"].as_str(), b["wake"].as_str()), (Some("project"), Some("Fab"), Some("in 7d"), Some(false), Some("9d"), Some(format!("{kb}\u{1f}").as_str())));
    assert!(b["threads"].as_array().unwrap().is_empty() && b["fold"] == "", "one line: nothing listed under a project that waits");
    assert!(!titles(sec(&v, "active")).contains(&"Board".to_string()) && !all_rows(&v).iter().any(|r| r["title"] == "Board" && r["kind"] != "project"), "and it is nowhere else");
    assert_eq!(menu_ids(&b["menu"]).iter().filter(|i| ["resume", "wait-more", "wait"].contains(&i.as_str())).collect::<Vec<_>>(), ["resume", "wait-more"]);
    assert!(sec(&v, "needs").is_null(), "not due: it asks nothing");
    // shut, the head still says what asks next
    let shut: HashSet<String> = ["sec:waiting.shut".to_string()].into(); let vs = view_at(&s, &shut, NOW);
    assert_eq!((sec(&vs, "waiting")["rows"].as_array().map(Vec::len), sec(&vs, "waiting")["summary"].as_str()), (Some(0), Some("Printed \u{b7} in 1d")));
    assert_eq!(act(&s, &rows_of(&s), "side-section", "sec:waiting.shut", &json!({}), NOW).unwrap().open_toggle.as_deref(), Some("sec:waiting.shut"));
    // two days on the print is due: a row of Needs you, last, with its answers; the section's head says so
    let v2 = view_at(&s, &none, NOW + 2 * DAY);
    let n = &sec(&v2, "needs")["rows"]; assert_eq!(n.as_array().unwrap().len(), 1);
    assert_eq!((n[0]["kind"].as_str(), n[0]["title"].as_str(), n[0]["label"].as_str(), n[0]["detail"].as_str(), n[0]["want"].as_str()), (Some("wait"), Some("Printed"), Some("Print"), Some("Print done?"), Some("check")));
    assert_eq!(n[0]["actions"], json!([{"label":"Resume","action":"project-wait","value":format!("{kp}\u{1f}")},{"label":"+3d","action":"project-wait","value":format!("{kp}\u{1f}+3d")}]));
    assert_eq!(titles(sec(&v2, "waiting")), ["Board"], "a due wait has left Waiting: Needs you is the one place that says it"); assert!(titles(sec(&v2, "active")).contains(&"Printed".to_string()));
    let order = ids(&v2); assert!(order.iter().position(|x| x == "needs") < order.iter().position(|x| x == "waiting") && order.iter().position(|x| x == "waiting") < order.iter().position(|x| x == "active"), "{order:?}");
    // an ask outranks it
    let mut s_ask = life_world(); apply_sets(&mut s_ask, &[(format!("sidebar.wait.{kp}"), format!("print|{NOW}|{}", NOW + DAY))]); s_ask.apply(&ask("q9", "tn", "question"));
        assert_eq!(titles(sec(&view_at(&s_ask, &none, NOW + 2 * DAY), "needs")), ["T tn", "Printed"]);
    // +3 days puts the question off; Resume ends the wait and the project is back on the bench
    let more = sets_of(&s, "project-wait", &format!("{kp}\u{1f}+3d"), NOW + 2 * DAY).unwrap();
    assert_eq!(more, vec![(format!("sidebar.wait.{kp}"), format!("print|{NOW}|{}", NOW + 5 * DAY))], "what it waits on and since when are kept");
    let end = sets_of(&s, "project-wait", &format!("{kp}\u{1f}"), NOW).unwrap(); apply_sets(&mut s, &end);
    let v3 = view_at(&s, &none, NOW);
    assert_eq!(titles(sec(&v3, "waiting")), ["Board"]); assert!(titles(sec(&v3, "active")).contains(&"Printed".to_string()));
    assert!(sets_of(&s, "project-wait", &format!("{kp}\u{1f}+3d"), NOW).is_none(), "nothing to put off on a project that does not wait");
    // a pinned project that waits stays pinned, and says what it waits on there
    apply_sets(&mut s, &[(format!("sidebar.pin.{kb}"), "5".into())]);
    let v4 = view_at(&s, &none, NOW);
    assert!(sec(&v4, "waiting").is_null()); assert_eq!(sec(&v4, "pinned")["rows"][0]["waitTag"], "Fab");
}
#[test] fn an_old_project_is_ready_to_settle_and_recent_sweeps_them_in_one_press() {
    let mut s = life_world(); let k = keys_of(&s, &["Board", "Old"]); let (kb, ko) = (k[0].clone(), k[1].clone());
    let none = HashSet::new(); let v = view_at(&s, &none, NOW);
    let a = sec(&v, "active"); let row = |n: &str| a["rows"].as_array().unwrap().iter().find(|r| r["title"] == n).unwrap().clone();
    assert_eq!((row("Old")["settleReady"].as_bool(), row("Old")["settle"].as_str(), row("Old")["settleAction"].as_str(), row("Old")["age"].as_str()), (Some(true), Some(ko.as_str()), Some("project-archive"), Some("10d")));
    assert!(row("New")["settleReady"].is_null() && row("New")["age"] == "" && row("Printed")["settleReady"].is_null(), "something in the last week: not ready, and a young row says no age");
    assert_eq!((a["headAction"]["label"].as_str(), a["headAction"]["action"].as_str()), (Some("Settle 2"), Some("projects-settle")));
    // one that waits, one the person was just in, a pinned one: never ready
    let mut s2 = life_world(); apply_sets(&mut s2, &[(format!("sidebar.wait.{kb}"), format!("fab|{NOW}|0")), ("sidebar.visit.po".into(), (NOW - DAY).to_string())]);
    let v2 = view_at(&s2, &none, NOW);
    assert!(sec(&v2, "active")["headAction"].is_null() && sec(&v2, "waiting")["rows"][0]["settleReady"].is_null(), "{}", sec(&v2, "active"));
    assert_eq!(sec(&v2, "waiting")["summary"], "", "a wait with no date: the head says nothing of when");
    // the sweep: both go to Quiet, as Make quiet puts them
    let sw = sets_of(&s, "projects-settle", a["headAction"]["value"].as_str().unwrap(), NOW).unwrap();
    let mut keys: Vec<String> = sw.iter().map(|x| x.0.clone()).collect(); keys.sort(); let mut want = vec![format!("sidebar.archived.{kb}"), format!("sidebar.archived.{ko}"), "sidebar.swept".to_string()]; want.sort(); assert_eq!(keys, want);
    assert_eq!(a["headAction"]["names"], "Board, Old", "the button's tip says which projects it takes");
    apply_sets(&mut s, &sw);
    let v3 = view_at(&s, &none, NOW);
    assert_eq!(titles(sec(&v3, "active")), ["New", "Printed"]); assert_eq!(sec(&v3, "quiet")["count"], 2); assert!(sec(&v3, "active")["headAction"].is_null());
    // for ten minutes Quiet's head brings them back in one press
    let q = sec(&v3, "quiet"); assert_eq!((q["headAction"]["label"].as_str(), q["headAction"]["action"].as_str(), q["headAction"]["names"].as_str(), q["summary"].as_str()), (Some("Undo 2"), Some("projects-unsettle"), Some("Board, Old"), Some("nothing for 2w")));
    assert!(sec(&view_at(&s, &none, NOW + SWEEP_UNDO + 1), "quiet")["headAction"].is_null(), "after that it is the menu's Back to Active");
    { let mut s4 = life_world(); apply_sets(&mut s4, &sw); let back = sets_of(&s4, "projects-unsettle", q["headAction"]["value"].as_str().unwrap(), NOW + 60).unwrap(); apply_sets(&mut s4, &back);
      let v4 = view_at(&s4, &none, NOW + 61); assert!(sec(&v4, "quiet").is_null() && titles(sec(&v4, "active")).contains(&"Old".to_string()), "{v4}"); }
    assert!(sets_of(&s, "projects-settle", "nope", NOW).is_none());
    // putting a quiet project on a wait brings it out of Quiet
    let w = sets_of(&s, "project-wait", &format!("{ko}\u{1f}review"), NOW).unwrap(); assert!(w.contains(&(format!("sidebar.archived.{ko}"), String::new())));
}
#[test] fn an_unread_result_is_listed_first_and_shows_through_the_fold() {
    let out = |id: &str, v: &str| set(&format!("autosettle.output.{id}"), v, NOW - 50);
    let s = st(&[pc("p1", "Proj", "/w/p", NOW - 30 * DAY), tc("t1", "p1", NOW - 5 * DAY), turn("t1", "completed", NOW - 5 * DAY), out("t1", "m1"),
        tc("t2", "p1", NOW - 3600), turn("t2", "completed", NOW - 3600), out("t2", "m2"), set("autosettle.read.t2", "m2", NOW - 40),
        tc("t3", "p1", NOW - 5 * DAY), turn("t3", "completed", NOW - 5 * DAY), out("t3", "m3"), set("autosettle.read.t3", "m3", NOW - 40)]);
    let none = HashSet::new(); let v = view_at(&s, &none, NOW); let r = sec(&v, "recent");
    assert_eq!((r["title"].as_str(), r["count"].as_u64(), r["open"].as_bool(), r["more"].as_u64(), r["summary"].as_str()), (Some("Unread"), Some(1), Some(false), Some(0), Some("")), "shut on a calm Focus: the unread ones counted and listed (five days old: kept because it was not read)");
    assert_eq!(titles(r), ["T t1"], "Focus has room: the unread result shows through the fold");
    assert!(r["rows"][0]["detail"].is_null() && r["rows"][0]["unread"] == true && r["rows"][0]["label"] == "Unread");
    assert_eq!((r["headAction"]["label"].as_str(), r["headAction"]["action"].as_str()), (Some("Mark all read"), Some("recent-read-all")));
    // Mark all read clears unread in one action
    { let mut s2 = st(&[pc("p1", "Proj", "/w/p", NOW - 30 * DAY), tc("t1", "p1", NOW - 5 * DAY), turn("t1", "completed", NOW - 5 * DAY), out("t1", "m1"),
        tc("t2", "p1", NOW - 3600), turn("t2", "completed", NOW - 3600), out("t2", "m2"), set("autosettle.read.t2", "m2", NOW - 40)]);
      let sets = sets_of(&s2, "recent-read-all", r["headAction"]["value"].as_str().unwrap(), NOW).unwrap(); apply_sets(&mut s2, &sets);
      let v2 = view_at(&s2, &none, NOW); let r2 = sec(&v2, "recent");
      assert_eq!((r2["title"].as_str(), r2["count"].as_u64(), r2["headAction"].is_null()), (Some("Recently finished"), Some(1), true)); }
    // When all open rows are unread, summary does not repeat "<n> unread" beside the count
    { let s_all = st(&[pc("p1", "Proj", "/w/p", NOW - 30 * DAY), tc("t1", "p1", NOW - 3600), turn("t1", "completed", NOW - 3600), out("t1", "m1")]);
      let open: HashSet<String> = ["sec:recent".to_string()].into(); let v_all = view_at(&s_all, &open, NOW);
      assert_eq!((sec(&v_all, "recent")["count"].as_u64(), sec(&v_all, "recent")["summary"].as_str()), (Some(1), Some(""))); }
    // When >8 unread results exist, count reflects all of them, open shows all, and Mark all read clears every one in a single action
    { let mut evs = vec![pc("p1", "Proj", "/w/p", NOW - 30 * DAY)];
      for i in 0..12u64 {
          let id = format!("u{i}");
          evs.push(tc(&id, "p1", NOW - 3600 - i * 60));
          evs.push(turn(&id, "completed", NOW - 3600 - i * 60));
          evs.push(out(&id, &format!("m{i}")));
      }
      let mut s12 = st(&evs);
      let v12 = view_at(&s12, &none, NOW); let r12 = sec(&v12, "recent");
      assert_eq!((r12["title"].as_str(), r12["count"].as_u64(), r12["rows"].as_array().unwrap().len(), r12["more"].as_u64()), (Some("Unread"), Some(12), RECENT_FOLDED, Some(12 - RECENT_FOLDED as u64)));
      let open: HashSet<String> = ["sec:recent".to_string()].into();
      assert_eq!(sec(&view_at(&s12, &open, NOW), "recent")["rows"].as_array().unwrap().len(), 12, "open lists all 12 without truncating at 8");
      let sets = sets_of(&s12, "recent-read-all", r12["headAction"]["value"].as_str().unwrap(), NOW).unwrap();
      assert_eq!(sets.len(), 12, "Mark all read clears all 12 in one press");
      apply_sets(&mut s12, &sets);
      assert!(sec(&view_at(&s12, &none, NOW), "recent")["headAction"].is_null()); }
    // a full Focus (more than FOCUS_ROOM rows that ask): Unread is its head's one line, naming what is unread
    let mut evs = vec![pc("p1", "Proj", "/w/p", NOW - 30 * DAY), tc("t1", "p1", NOW - 5 * DAY), turn("t1", "completed", NOW - 5 * DAY), out("t1", "m1")];
    for i in 0..=FOCUS_ROOM { let id = format!("q{i}"); evs.push(tc(&id, "p1", NOW - 600)); evs.push(json!({"$":"PendingChanged","thread":id,"count":1,"at":NOW - 500})); }
    let full = st(&evs); let v = view_at(&full, &none, NOW); let r = sec(&v, "recent");
    assert!(sec(&v, "needs")["rows"].as_array().unwrap().len() > FOCUS_ROOM, "{:?}", ids(&v));
    assert_eq!((titles(r).len(), r["more"].as_u64(), r["summary"].as_str()), (0, Some(0), Some("T t1")), "shut, its rows are a press away: Focus fits one screen");
    let open: HashSet<String> = ["sec:recent".to_string()].into(); let v = view_at(&s, &open, NOW);
    assert_eq!(titles(sec(&v, "recent")), ["T t1", "T t2"], "unread first, then the newest"); assert_eq!((sec(&v, "recent")["title"].as_str(), sec(&v, "recent")["count"].as_u64(), sec(&v, "recent")["summary"].as_str(), sec(&v, "recent")["more"].as_u64()), (Some("Recently finished"), Some(2), Some("1 unread"), Some(0))); assert!(sec(&v, "recent")["rows"][1]["unread"].is_null());
}
#[test] fn a_thread_that_only_watches_its_order_makes_its_project_wait_on_the_fab() {
    let mut s = life_world(); let none = HashSet::new();
    let in_waiting = |v: &Value| v.as_array().unwrap().iter().filter(|x| x["id"] == "waiting").flat_map(|x| x["rows"].as_array().cloned().unwrap_or_default()).any(|r| r["title"] == "Board");
    assert!(!in_waiting(&view_at(&s, &none, NOW)));
    s.apply(&set("order.wait.tb", "1", NOW - 6 * DAY));
    let v = view_at(&s, &none, NOW); let w = sec(&v, "waiting");
    let b = w["rows"].as_array().unwrap().iter().find(|r| r["title"] == "Board").expect("the project of the order waits, with no tag and no recorded step");
    assert_eq!(b["waitTag"], "Fab"); assert_eq!(w["tab"], "focus");
    assert!(v.as_array().unwrap().iter().filter(|x| x["id"] == "running").flat_map(|x| x["rows"].as_array().cloned().unwrap_or_default()).all(|x| x["id"] != "tb"), "the thread that only watches the order is not in Running: its project's row of Waiting stands for it");
    // a thread that also works (a shell of its own) is no order alone
    let mut s2 = life_world(); s2.apply(&set("order.wait.tb", "1", NOW - 6 * DAY)); s2.apply(&set("bg.tb", "b1\tmake\t\t\tshell", NOW - 6 * DAY));
    assert!(!in_waiting(&view_at(&s2, &none, NOW)));
}
#[test] fn a_placed_order_is_a_wait_nobody_has_to_set() {
    assert_eq!(order_wait("placed", 100), Some(Wait { on: "fab", since: 100, until: 100 + ORDER_MADE })); assert_eq!(order_wait("shipped", 100).unwrap().until, 100 + ORDER_SHIPPED);
    assert!(order_wait("delivered", 100).unwrap().due(100) && order_wait("quoted", 100).is_none() && order_wait("expired", 100).is_none());
    let mut s = life_world(); let kb = keys_of(&s, &["Board"])[0].clone(); let none = HashSet::new();
    s.apply(&set("order.state.tb", &format!("placed|{}", NOW - 2 * DAY), NOW - 2 * DAY));
    let v = view_at(&s, &none, NOW); let w = sec(&v, "waiting");
    assert_eq!(titles(w), ["Board"]); assert_eq!((w["rows"][0]["waitTag"].as_str(), w["rows"][0]["waitWhen"].as_str(), w["summary"].as_str()), (Some("Fab"), Some("in 8d"), Some("Board \u{b7} in 8d")));
    // shipped: sooner; delivered: it asks at once
    s.apply(&set("order.state.tb", &format!("shipped|{}", NOW - DAY), NOW - DAY)); assert_eq!(sec(&view_at(&s, &none, NOW), "waiting")["rows"][0]["waitWhen"], "in 4d");
    s.apply(&set("order.state.tb", &format!("delivered|{NOW}"), NOW));
    let v = view_at(&s, &none, NOW); assert!(sec(&v, "waiting").is_null()); assert_eq!((sec(&v, "needs")["rows"][0]["title"].as_str(), sec(&v, "needs")["rows"][0]["detail"].as_str()), (Some("Board"), Some("Boards arrived?")));
    // Resume ends it for this order; a newer order starts a new wait
    let end = sets_of(&s, "project-wait", &format!("{kb}\u{1f}"), NOW + 60).unwrap(); assert_eq!(end, vec![(format!("sidebar.wait.{kb}"), format!("off|{}|0", NOW + 60))]);
    apply_sets(&mut s, &end); let v = view_at(&s, &none, NOW + 120); assert!(sec(&v, "waiting").is_null() && sec(&v, "needs").is_null(), "{v}");
    s.apply(&set("order.state.tb", &format!("placed|{}", NOW + 3600), NOW + 3600)); assert_eq!(titles(sec(&view_at(&s, &none, NOW + 7200), "waiting")), ["Board"]);
    // putting it off makes the wait the person's own, with what it waits on and since when kept
    let more = sets_of(&s, "project-wait", &format!("{kb}\u{1f}+1w"), NOW + 7200).unwrap(); assert_eq!(more, vec![(format!("sidebar.wait.{kb}"), format!("fab|{}|{}", NOW + 3600, NOW + 7200 + 7 * DAY))]);
}

/// A thread a project's page made to carry its panes is in no list until someone writes in it.
#[test] fn a_page_host_nobody_wrote_in_is_in_no_list() {
    let evs = vec![pc("p1", "Proj", "/nowhere/proj", NOW - 100), tc("t1", "p1", NOW - 90), set("sidebar.pagehost.t1", "1", NOW - 89), tc("t2", "p1", NOW - 80)];
    let rows_of = |s: &State| -> Vec<String> { let rows = merged_projects(s, &[], &|_| false, &|_| String::new(), "desk", &[]);
        let pg = page(s, &rows, &rows[0].key, &ctx(&HashSet::new()), true);
        pg["sections"].as_array().unwrap().iter().flat_map(|x| x["rows"].as_array().cloned().unwrap_or_default()).map(|r| r["id"].as_str().unwrap_or("").rsplit('|').next().unwrap().to_string()).collect() };
    let s = st(&evs);
    assert!(page_host_quiet(&s, "t1") && !page_host_quiet(&s, "t2"));
    assert_eq!(rows_of(&s), ["t2"], "only the thread the person made");
    let mut said = evs.clone(); said.push(json!({"$":"MessagePosted","thread":"t1","msg":"m1","role":"user","text":"hello","at":NOW-10}));
    let s = st(&said);
    assert!(!page_host_quiet(&s, "t1"), "its first message makes it a thread like any other");
    assert!(rows_of(&s).contains(&"t1".to_string()));
}

#[test] fn every_section_is_under_a_tab_and_the_tabs_count_what_asks_what_runs_and_the_projects() {
    for id in ["needs", "running", "waiting", "recent", "agenda", "stale"] { assert_eq!(tab_of(id), "focus", "{id}"); }
    for id in ["pinned", "active", "all", "quiet", "chats", "group:g1"] { assert_eq!(tab_of(id), "projects", "{id}"); }
    assert_eq!(tab_of("bub"), "", "Bub is the crew's");
    let v = json!([{"id":"needs","kind":"threads","count":2},{"id":"running","kind":"threads","count":3},
        {"id":"waiting","kind":"waiting","count":2,"rows":[{"kind":"project"},{"id":"t"}]},{"id":"pinned","kind":"projects","count":1},{"id":"active","kind":"projects","count":8},{"id":"all","kind":"projects","count":12,"rows":[]}]);
    let t = tabs(&v, 1);
    assert_eq!(t[1], json!({"id":"focus","title":"Focus","count":2,"tone":"bad"}), "what waits on the person counts first");
    assert_eq!(t[2], json!({"id":"projects","title":"Projects","count":22,"tone":""}), "every project once: pinned, bench, all, and the ones that wait");
    assert_eq!(t[0], json!({"id":"crew","title":"Crew","count":1,"tone":"bad"}));
    let calm = tabs(&json!([{"id":"running","kind":"threads","count":3}]), 0);
    assert_eq!((calm[1]["count"].as_u64(), calm[1]["tone"].as_str(), calm[0]["tone"].as_str()), (Some(3), Some("run"), Some("")), "nothing asks: Focus counts what runs");
    // custom tab order saved in sidebar.tabs via tabs-order
    let mut s = one(&[]);
    let sets = sets_of(&s, "tabs-order", "crew,focus,projects", NOW).unwrap();
    assert_eq!(sets, vec![(SIDE_TABS.to_string(), "crew,focus,projects".to_string())]);
    apply_sets(&mut s, &sets);
    let custom = tabs_for(&s, &v, 1);
    assert_eq!((custom[0]["id"].as_str(), custom[1]["id"].as_str(), custom[2]["id"].as_str()), (Some("crew"), Some("focus"), Some("projects")));
    assert_eq!(parse_tab_order("projects,bogus,projects"), vec!["projects", "crew", "focus"]);
    assert_eq!(tab_order(&one(&[])), vec!["crew", "focus", "projects"], "nothing saved: the crew is on top");
    // the panes: all open at their default weights; a fold and a divider's drag are the hub's, so every client follows
    let fresh = one(&[]);
    let p = tabs_for(&fresh, &v, 0);
    assert_eq!(p.as_array().unwrap().iter().map(|t| (t["id"].as_str().unwrap(), t["open"].as_bool().unwrap(), t["size"].as_u64().unwrap())).collect::<Vec<_>>(), [("crew", true, 20), ("focus", true, 40), ("projects", true, 40)]);
    let mut s = one(&[]);
    let sets = sets_of(&s, "pane-fold", "focus", NOW).unwrap(); assert_eq!(sets, vec![(PANE_SHUT.to_string(), "focus".to_string())]); apply_sets(&mut s, &sets);
    let sets = sets_of(&s, "pane-size", "crew=30,focus=0,bogus=9", NOW).unwrap(); assert_eq!(sets, vec![(PANE_SIZE.to_string(), "crew=30,focus=1,projects=40".to_string())]); apply_sets(&mut s, &sets);
    let p = tabs_for(&s, &v, 0);
    assert_eq!((p[1]["id"].as_str(), p[1]["open"].as_bool(), p[1]["size"].as_u64(), p[0]["size"].as_u64()), (Some("focus"), Some(false), Some(1), Some(30)));
    let sets = sets_of(&s, "pane-fold", "focus", NOW).unwrap(); assert_eq!(sets, vec![(PANE_SHUT.to_string(), String::new())], "a second press opens it again");
    assert!(sets_of(&s, "pane-fold", "bogus", NOW).is_none() && sets_of(&s, "pane-size", "wide", NOW).is_none());
}

#[test] fn every_head_with_rows_folds_and_every_row_and_head_says_what_it_is_by_its_glyph() {
    // a thread that asks, one that runs, one that finished, in one project the person pinned
    let evs = vec![tc("t2", "p1", NOW - 80), ask("q2", "t2", "approval"), tc("t3", "p1", NOW - 70), turn("t3", "running", NOW - 60), tc("t4", "p1", NOW - 50), turn("t4", "completed", NOW - 40)];
    let s = one(&evs); let rows = rows_of(&s); let key = rows[0].key.clone();
    let mut pinned = evs.clone(); pinned.push(set(&format!("sidebar.pin.{key}"), "1", NOW - 1));
    let s = one(&pinned); let rows = rows_of(&s);
    let none = HashSet::new(); let v = build(&s, &rows, &Value::Null, &ctx(&none));
    for id in ["needs", "running", "pinned"] {
        let x = sec(&v, id);
        assert_eq!((x["fold"].as_bool(), x["open"].as_bool(), x["toggle"].as_str()), (Some(true), Some(true), Some(shut_key(id).as_str())), "{id} folds, open at first");
        assert_eq!(x["glyph"].as_str(), Some(section_glyph(id)), "{id} has its glyph"); assert!(!section_glyph(id).is_empty());
        assert!(act(&s, &rows, "side-section", &shut_key(id), &json!({}), NOW).unwrap().open_toggle.as_deref() == Some(shut_key(id).as_str()), "{id}'s fold is a press the hub takes");
    }
    assert_eq!(sec(&v, "needs")["rows"][0]["glyph"], "circle-alert", "an approval");
    assert_eq!(sec(&v, "running")["rows"][0]["glyph"], "circle-play");
    assert_eq!((sec(&v, "recent")["glyph"].as_str(), sec(&v, "recent")["fold"].as_bool()), (None, Some(true)));
    // shut: its head and count stay, its rows go; a search opens it again
    let shut: HashSet<String> = [shut_key("needs"), shut_key("pinned")].into();
    let v = build(&s, &rows, &Value::Null, &ctx(&shut));
    assert_eq!((sec(&v, "needs")["open"].as_bool(), sec(&v, "needs")["count"].as_u64(), sec(&v, "needs")["rows"].as_array().unwrap().len()), (Some(false), Some(1), 0));
    assert!(sec(&v, "pinned")["rows"].as_array().unwrap().is_empty() && sec(&v, "running")["open"] == true, "only what was shut");
    let v = build(&s, &rows, &Value::Null, &Ctx { query: "T", ..ctx(&shut) });
    assert_eq!(sec(&v, "needs")["open"], true, "a search lists every hit");
    // a head with no rows does not fold (nothing to put away), and an unknown fold is refused
    assert!(act(&s, &rows, "side-section", "sec:nonsense.shut", &json!({}), NOW).is_none());
    // the words of a glyph, one per state (done has no circle-check glyph; the project badge leads Focus rows)
    assert_eq!([glyph("needs", "question"), glyph("needs", "sign-in"), glyph("failed", ""), glyph("interrupted", ""), glyph("monitoring", ""), glyph("limit", ""), glyph("done", ""), glyph("idle", "")],
        ["message-square", "user", "circle-x", "circle-pause", "radio", "clock", "", "circle"]);
    assert_eq!((clean_summary("Thread summary: Added the port numbers"), clean_summary("  Summary: x "), clean_summary("Plain")), ("Added the port numbers".into(), "x".into(), "Plain".into()));
}

#[test] fn sections_jump_and_cached_merged_parity_and_bench_8k() {
    use crate::present::merged::{merged_projects_in, CachedMerged};
    let mut st = State::new();
    let n_projs = 84usize;
    let n_threads_per = 100usize; // 8,400 threads
    let now = 1_750_000_000u64;
    for pi in 0..n_projs {
        let pid = format!("p{pi:02}");
        st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {pi:02}"),"root":format!("/home/user/work/p{pi:02}"),"at":now - 10_000_000}));
        for ti in 0..n_threads_per {
            let tid = format!("t{pi:02}_{ti:03}");
            let act = if ti < 15 { now - (ti as u64) * 3600 } else { now - 20 * 86400 - (ti as u64) * 600 };
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {pi:02}-{ti:03}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":act}));
            let turn_st = if pi < 3 && ti == 0 { "running" } else { "completed" };
            st.apply(&json!({"$":"TurnChanged","thread":tid,"state":turn_st,"at":act}));
        }
    }
    // Add task folders on active projects and 20k filler settings to exercise BTreeMap lookup paths.
    st.apply(&json!({"$":"SettingSet","key":"sidebar.folder.def.f1","value":r#"{"p":"here/p00","at":100}"#,"at":100}));
    st.apply(&json!({"$":"SettingSet","key":"sidebar.folder.name.f1","value":"Sprint 1","at":100}));
    st.apply(&json!({"$":"SettingSet","key":"sidebar.folder.of.t00_001","value":"f1","at":100}));
    for pi in 0..10 {
        for ti in 0..10 {
            let tid = format!("t{pi:02}_{ti:03}");
            st.apply(&json!({"$":"SettingSet","key":format!("autosettle.output.{tid}"),"value":"out1","at":now - 100}));
            if ti > 0 {
                st.apply(&json!({"$":"SettingSet","key":format!("autosettle.read.{tid}"),"value":"out1","at":now - 90}));
            }
        }
    }
    // Ended swarms to verify deferred JSON materialization in `jump`
    for si in 0..40 {
        st.apply(&json!({"$":"RoomSet","id":format!("sw-{si}"),"name":format!("Swarm {si}"),"members":"","kind":"swarm","project":format!("p{:02}", si % 20),"state":"done","at":now - 86400 * 5 - si as u64}));
    }
    for i in 0..20_000 {
        st.apply(&json!({"$":"SettingSet","key":format!("tok.t.filler{i:05}"),"value":"1/10/10/0/0/100/100","at":1}));
    }

    let merged = merged_projects_in(&st, &[], &|_| false, &|_| String::new(), &|_| String::new(), "here", &[], &|_| String::new(), &|_| String::new());
    let cm = CachedMerged::from_merged(&merged, &st, &[]);
    let hydrated = cm.hydrate(&st, &[]);
    assert_eq!(merged.len(), hydrated.len());
    for (a, b) in merged.iter().zip(&hydrated) {
        assert_eq!(a.key, b.key);
        assert_eq!(a.threads.len(), b.threads.len());
        for (ta, tb) in a.threads.iter().zip(&b.threads) {
            assert_eq!((ta.id.as_ref(), ta.title.as_ref(), ta.activity), (tb.id.as_ref(), tb.title.as_ref(), tb.activity));
        }
    }

    let open = HashSet::new();
    let c = Ctx { hub: "h", now, query: "", open: &open, selected: "t00_000" };
    // Parity: build_and_jump_cached_with_groups vs standalone build + jump
    let (s_comb, j_comb, _) = build_and_jump_cached_with_groups(&st, &hydrated, &Value::Null, &c, None, None);
    let s_solo = build(&st, &merged, &Value::Null, &c);
    let j_solo = jump(&st, &merged, &c);
    assert_eq!(s_comb, s_solo, "combined sections must match standalone build");
    assert_eq!(j_comb, j_solo, "combined jump must match standalone jump");

    let iters = 10u32;
    let t_cm0 = std::time::Instant::now();
    for _ in 0..iters {
        let cm2 = CachedMerged::from_merged(&merged, &st, &[]);
        let _h = cm2.hydrate(&st, &[]);
    }
    let cm_ms = t_cm0.elapsed().as_secs_f64() * 1000.0 / f64::from(iters);

    let t_sec0 = std::time::Instant::now();
    for _ in 0..iters {
        let _ = build_and_jump_cached_with_groups(&st, &hydrated, &Value::Null, &c, Some(Value::Null), Some(Value::Null));
    }
    let sec_ms = t_sec0.elapsed().as_secs_f64() * 1000.0 / f64::from(iters);

    let t_both0 = std::time::Instant::now();
    for _ in 0..iters {
        let _ = build_and_jump_cached_with_groups(&st, &hydrated, &Value::Null, &c, None, None);
    }
    let both_ms = t_both0.elapsed().as_secs_f64() * 1000.0 / f64::from(iters);
    let jump_ms = (both_ms - sec_ms).max(0.0);
    eprintln!("SECTIONS_JUMP_8K_BENCH (8400 threads, 84 projs, 40 swarms, 20k settings): CachedMerged(from+hydrate)={cm_ms:.2}ms sections={sec_ms:.2}ms jump={jump_ms:.2}ms both={both_ms:.2}ms");
}

#[test]
fn sections_page_hoisted_parity_and_truncation() {
    let mut st = State::new();
    let mut far_st = State::new();
    st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Main Board","root":"/tmp/main-board","at":NOW - 5000}));
    st.apply(&json!({"$":"ProjectCreated","id":"p2","title":"Aux Board","root":"/tmp/aux-board","at":NOW - 4900}));
    st.apply(&json!({"$":"SettingSet","key":"sidebar.group.name.g1","value":"Hardware","at":NOW - 4800}));
    st.apply(&json!({"$":"SettingSet","key":"sidebar.group.of.p1","value":"g1","at":NOW - 4800}));
    // 1 running, 1 needs, 5 recent, 85 done (triggers PAGE=60 + Older=25)
    st.apply(&tc("t_run", "p1", NOW - 10));
    st.apply(&turn("t_run", "running", NOW - 5));
    st.apply(&tc("t_need", "p1", NOW - 20));
    st.apply(&ask("q1", "t_need", "question"));
    for i in 0..5usize {
        let id = format!("t_rec_{i}");
        st.apply(&tc(&id, "p1", NOW - 30 - i as u64));
    }
    for i in 0..85usize {
        let id = format!("t_done_{i:03}");
        st.apply(&tc(&id, "p1", NOW - 200 - i as u64));
        st.apply(&turn(&id, "completed", NOW - 200 - i as u64));
        st.apply(&json!({"$":"ThreadSettled","id":id,"manual":true,"at":NOW - 190 - i as u64}));
    }
    // Remote project copy with 1 hidden far thread and 1 active far thread
    far_st.apply(&json!({"$":"ProjectCreated","id":"m1~p1","title":"Main Board","root":"/tmp/main-board","at":NOW - 5000}));
    far_st.apply(&json!({"$":"ThreadCreated","id":"m1~tf1","project":"m1~p1","title":"Far Run","at":NOW - 15}));
    far_st.apply(&json!({"$":"TurnChanged","thread":"m1~tf1","state":"running","at":NOW - 12}));
    far_st.apply(&json!({"$":"ThreadCreated","id":"m1~tf_hid","project":"m1~p1","title":"Far Hid","at":NOW - 16}));
    far_st.apply(&json!({"$":"TurnChanged","thread":"m1~tf_hid","state":"running","at":NOW - 14}));
    st.apply(&set("sidebar.hide.m1~tf_hid", &(NOW - 10).to_string(), NOW - 10));

    let far = vec![("mac".to_string(), &far_st)];
    let origin = |id: &str| if id == "m1~p1" { "desk/p1".to_string() } else { String::new() };
    let rows = merged_projects(&st, &far, &|_| false, &origin, "desk", &[]);
    let key = rows.iter().find(|r| r.here.as_deref() == Some("p1")).unwrap().key.clone();

    let open_empty = HashSet::new();
    let c_closed = Ctx { hub: "h", now: NOW, query: "", open: &open_empty, selected: "t_run" };
    let p_closed = page(&st, &rows, &key, &c_closed, false);
    assert_eq!(p_closed["moveTo"], move_targets(&st, &rows), "moveTo must match move_targets");
    assert_eq!(p_closed["sections"][0]["rows"].as_array().unwrap().len(), 2, "local + remote running (hidden far thread excluded)");
    assert_eq!(p_closed["sections"][1]["rows"].as_array().unwrap().len(), 1, "needs");
    assert_eq!(p_closed["sections"][2]["rows"].as_array().unwrap().len(), 6, "5 local recent + 1 hidden far idle thread");
    assert_eq!(p_closed["sections"][3]["count"], 85);
    assert!(p_closed["sections"][3]["rows"].as_array().unwrap().is_empty(), "done rows empty when collapsed");
    assert_eq!(p_closed["sections"][4]["id"], "older");
    assert_eq!(p_closed["sections"][4]["count"], 0, "older count 0 when done collapsed");

    let p_done = page(&st, &rows, &key, &c_closed, true);
    assert_eq!(p_done["sections"][3]["rows"].as_array().unwrap().len(), 60, "PAGE done rows when expanded");
    assert_eq!(p_done["sections"][4]["count"], 25);
    assert!(p_done["sections"][4]["rows"].as_array().unwrap().is_empty(), "older rows empty until page-older open");

    let open_older: HashSet<String> = ["page-older".to_string()].into();
    let c_older = Ctx { hub: "h", now: NOW, query: "", open: &open_older, selected: "t_run" };
    let p_older = page(&st, &rows, &key, &c_older, true);
    assert_eq!(p_older["sections"][3]["rows"].as_array().unwrap().len(), 60);
    assert_eq!(p_older["sections"][4]["rows"].as_array().unwrap().len(), 25, "all 25 older rows present when expanded");
}

#[test]
fn section_timestamps_near_max_do_not_wrap_into_the_past() {
    for state in ["paid", "placed", "shipped"] {
        let wait = order_wait(state, u64::MAX - 1).unwrap();
        assert_eq!(wait.until, u64::MAX);
        assert!(!wait.due(NOW));
    }
    let s = one(&[set(SWEPT, &format!("{}\u{1f}p1", u64::MAX - 1), NOW)]);
    assert_eq!(swept(&s, NOW), Some(vec!["p1".to_owned()]));
}

#[test]
fn thread_section_moves_rows_and_preserves_wire_order() {
    let rows = vec![json!({"id":"t1","title":"Board","menu":[{"id":"open"}]})];
    let expected = json!({"id":"running","kind":"threads","title":"Running","count":rows.len(),"rows":rows});
    let buffer = rows.as_ptr();
    let section = thread_section("running", "Running", rows);
    assert_eq!(section["rows"].as_array().unwrap().as_ptr(), buffer);
    assert_eq!(serde_json::to_vec(&section).unwrap(), serde_json::to_vec(&expected).unwrap());
}

#[test]
#[ignore = "manual comparison of section assembly, including destruction"]
fn bench_thread_section_assembly() {
    let rows: Vec<_> = (0..60).map(|i| json!({
        "id":format!("t{i}"), "title":"Board", "word":"running",
        "menu":[{"id":"open","label":"Open"},{"id":"move","label":"Move"}]
    })).collect();
    let measure = |assemble: fn(Vec<Value>) -> Value| {
        let inputs = vec![rows.clone(); 200];
        let start = std::time::Instant::now();
        for input in inputs { std::hint::black_box(assemble(input)); }
        start.elapsed()
    };
    let old = measure(|rows| json!({"id":"running","kind":"threads","title":"Running","count":rows.len(),"rows":rows}));
    let new = measure(|rows| thread_section("running", "Running", rows));
    eprintln!("200 sections of 60 rows each: serialize={old:?}, move={new:?}");
}

#[test]
#[ignore = "manual 10k-thread / 133k-setting release benchmark"]
fn bench_10k_sections_hydrate_usage() {
    use crate::present::merged::{merged_projects_in, CachedMerged};
    use crate::present::keys::usage_and_chip;

    let mut st = State::new();
    let n_projs = 90usize;
    let n_threads_per = 113usize; // 10,170 threads
    let now = 1_750_000_000u64;

    // 90 projects, 10,170 threads
    for pi in 0..n_projs {
        let pid = format!("p{pi:02}");
        st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {pi:02}"),"root":format!("/home/user/work/p{pi:02}"),"at":now - 10_000_000}));
        if pi < 4 {
            st.apply(&json!({"$":"SettingSet","key":format!("sidebar.pin.here/{pid}"),"value":(now - 1000 + pi as u64).to_string(),"at":now - 1000}));
        } else if pi < 16 {
            st.apply(&json!({"$":"SettingSet","key":format!("sidebar.visit.{pid}"),"value":(now - (pi as u64) * 3600).to_string(),"at":now - 1000}));
        }
        for ti in 0..n_threads_per {
            let tid = format!("t{pi:02}_{ti:03}");
            let act = if ti < 10 {
                now - (ti as u64) * 1800
            } else if ti < 30 {
                now - 5 * 86400 - (ti as u64) * 600
            } else {
                now - 25 * 86400 - (ti as u64) * 600
            };
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {pi:02}-{ti:03}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"claude-opus-4-6","at":act}));
            let turn_st = if pi < 4 && ti == 0 {
                "running"
            } else if pi < 2 && ti == 1 {
                "failed"
            } else if ti % 11 == 0 {
                "failed"
            } else if ti % 17 == 0 {
                "interrupted"
            } else {
                "completed"
            };
            st.apply(&json!({"$":"TurnChanged","thread":tid,"state":turn_st,"at":act}));
            if ti > 2 && (ti % 11 == 0 || ti % 17 == 0) {
                st.apply(&json!({"$":"ThreadSettled","id":tid,"at":act + 10}));
            }
            if pi < 3 && ti == 2 {
                st.apply(&json!({"$":"ThreadPinned","id":tid,"pinned":true,"at":act}));
            }
            // ~35% delegated task children (realistic PB_TASK_CHILD load)
            if ti >= 40 && ti < 80 {
                let par = format!("t{pi:02}_000");
                st.apply(&json!({"$":"TaskDelegated","task":format!("tk_{pi}_{ti}"),"parent":par,"child":tid,"at":act}));
            }
        }
    }
    // 185 rooms: 5 live swarms, 150 ended swarms, 30 regular rooms
    for si in 0..185usize {
        let pi = si % n_projs;
        let pid = format!("p{pi:02}");
        if si < 5 {
            let mut mems = Vec::new();
            for m in 0..6 {
                let tid = format!("t{pi:02}_{:03}", 80 + m);
                mems.push(format!("thread:{tid}"));
                st.apply(&json!({"$":"SettingSet","key":format!("room.member.sw-{si}.thread:{tid}"),"value":format!(r#"{{"name":"worker-{m}"}}"#),"at":now - 100}));
            }
            st.apply(&json!({"$":"RoomSet","id":format!("sw-{si}"),"name":format!("Live Swarm {si}"),"members":mems.join(","),"kind":"swarm","project":pid,"state":"active","at":now - 300}));
        } else if si < 155 {
            let mut mems = Vec::new();
            for m in 0..8 {
                let tid = format!("t{pi:02}_{:03}", 86 + (m % 25));
                mems.push(format!("thread:{tid}"));
            }
            st.apply(&json!({"$":"RoomSet","id":format!("sw-{si}"),"name":format!("Ended Swarm {si}"),"members":mems.join(","),"kind":"swarm","project":pid,"state":"done","at":now - 86400 * 3 - si as u64}));
        } else {
            st.apply(&json!({"$":"RoomSet","id":format!("rm-{si}"),"name":format!("Room {si}"),"members":"","kind":"room","project":pid,"state":"active","at":now - 86400}));
        }
    }
    // Recent unread threads
    for pi in 0..15 {
        for ti in 0..3 {
            let tid = format!("t{pi:02}_{ti:03}");
            st.apply(&json!({"$":"SettingSet","key":format!("autosettle.output.{tid}"),"value":"out1","at":now - 100}));
        }
    }
    // Lead bot thread with 500 children for usage_and_chip benchmark
    st.apply(&json!({"$":"BotSet","id":"bub","name":"Bub","thread":"t_bub","at":now - 10000}));
    st.apply(&json!({"$":"SettingSet","key":"uber.bot","value":"bub","at":now - 10000}));
    st.apply(&json!({"$":"ThreadCreated","id":"t_bub","project":"p00","title":"Bub","env":"local","branch":"","worktree":"","provider":"claude","model":"claude-opus-4-6","at":now - 10000}));
    st.apply(&json!({"$":"TurnChanged","thread":"t_bub","state":"running","at":now - 5}));
    st.apply(&json!({"$":"SettingSet","key":"turn.last.t_bub","value":format!("100/200/0/50/0/1000/{}/irwoc/claude|claude-opus-4-6", now - 5),"at":now - 5}));
    st.apply(&json!({"$":"SettingSet","key":"tok.t.t_bub","value":"10/50000/100000/0/5000/0/500000000/10/10","at":now - 5}));
    st.apply(&json!({"$":"SettingSet","key":"tok.tm.t_bub","value":"claude|claude-opus-4-6\t10/50000/100000/0/5000/0/500000000/10/10/0/0","at":now - 5}));
    for ci in 0..500usize {
        let cid = format!("bub_kid_{ci:04}");
        st.apply(&json!({"$":"ThreadCreated","id":cid,"project":"p00","title":format!("Kid {ci}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"claude-opus-4-6","at":now - 1000}));
        st.apply(&json!({"$":"TaskDelegated","task":format!("btk_{ci}"),"parent":"t_bub","child":cid,"at":now - 1000}));
        st.apply(&json!({"$":"SettingSet","key":format!("tok.t.{cid}"),"value":"3/12000/40000/0/1500/0/120000000/3/3","at":now - 500}));
        st.apply(&json!({"$":"SettingSet","key":format!("tok.tm.{cid}"),"value":"claude|claude-opus-4-6\t2/8000/30000/0/1000/0/80000000/2/2/0/0\ncodex|gpt-5.4\t1/4000/10000/0/500/0/40000000/1/1/0/0","at":now - 500}));
    }
    // Fill settings to ~133,375 entries
    let cur_settings = st.settings.len();
    for i in cur_settings..133_375 {
        st.settings.insert(format!("tok.t.filler{i:06}"), "1/100/200/0/50/0/1000/1/1".to_string());
    }

    let merged = merged_projects_in(&st, &[], &|_| false, &|_| String::new(), &|_| String::new(), "here", &[], &|_| String::new(), &|_| String::new());
    let cm = CachedMerged::from_merged(&merged, &st, &[]);
    let hydrated = cm.hydrate(&st, &[]);
    let open = HashSet::new();
    let c = Ctx { hub: "h", now, query: "", open: &open, selected: "t00_000" };

    // Parity check at 10k scale: hydrated + combined must match standalone merged + build + jump identically
    let (s_comb, j_comb, _, _) = build_and_jump_cached_with_chats(&st, &hydrated, &Value::Null, &c, None, None, None);
    let s_solo = build(&st, &merged, &Value::Null, &c);
    let j_solo = jump(&st, &merged, &c);
    assert_eq!(s_comb, s_solo, "10k combined sections must match standalone build identically");
    assert_eq!(j_comb, j_solo, "10k combined jump must match standalone jump identically");

    // Warm up
    let _ = cm.hydrate(&st, &[]);
    let _ = build_and_jump_cached_with_chats(&st, &hydrated, &Value::Null, &c, Some(Value::Null), Some(Value::Null), Some(Value::Null));

    let iters = 20usize;
    let t0 = std::time::Instant::now();
    for _ in 0..iters {
        std::hint::black_box(cm.hydrate(&st, &[]));
    }
    let hydrate_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let breakdown = perf_breakdown(&st, &hydrated, &Value::Null, &c, iters);

    let t1 = std::time::Instant::now();
    for _ in 0..iters {
        std::hint::black_box(build_and_jump_cached_with_chats(&st, &hydrated, &Value::Null, &c, Some(Value::Null), Some(Value::Null), Some(Value::Null)));
    }
    let sec_cached_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    // usage_and_chip benchmarks
    let _ = usage_and_chip(&st, "t_bub", now);
    let t2 = std::time::Instant::now();
    for i in 0..iters {
        // Every 60s tick crosses USAGE_CACHE valid_until ("just now" -> "1m" -> "2m" ...)
        std::hint::black_box(usage_and_chip(&st, "t_bub", now + 60 * (i as u64 + 1)));
    }
    let usage_tick_ms = t2.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let t3 = std::time::Instant::now();
    for i in 0..iters {
        // Parent live turn update (turn.live.t_bub)
        st.apply(&json!({"$":"SettingSet","key":"turn.live.t_bub","value":format!("{}/0/0/10/100", 100 + i),"at":now + 100}));
        std::hint::black_box(usage_and_chip(&st, "t_bub", now + 100));
    }
    let usage_self_live_ms = t3.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let t4 = std::time::Instant::now();
    for i in 0..iters {
        // Bot accounts.inventory / usage_acct_rev tick
        st.apply(&json!({"$":"SettingSet","key":"allowance.claude","value":format!(r#"{{"email":"a{i}@example.com"}}"#),"at":now + 200}));
        std::hint::black_box(usage_and_chip(&st, "t_bub", now + 200));
    }
    let usage_acct_tick_ms = t4.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    eprintln!(
        "BENCH_10K (threads={} settings={} projs={} rooms={}): hydrate={hydrate_ms:.3}ms | sec_cached={sec_cached_ms:.3}ms | breakdown=({breakdown}) | usage_500kids(tick={usage_tick_ms:.3}ms self_live={usage_self_live_ms:.3}ms acct_tick={usage_acct_tick_ms:.3}ms)",
        st.threads.len(), st.settings.len(), st.projects.len(), st.rooms_nav.len()
    );
}

#[test]
fn hydrate_incremental_reorder_parity_and_bench_11k() {
    use crate::present::merged::{merged_projects_in, CachedMerged};

    let mut st = State::new();
    let n_projs = 98usize;
    let n_threads_per = 117usize; // 11,466 threads
    let now = 1_750_000_000u64;
    for pi in 0..n_projs {
        let pid = format!("p{pi:02}");
        st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {pi:02}"),"root":format!("/home/user/work/p{pi:02}"),"at":now - 10_000_000}));
        for ti in 0..n_threads_per {
            let tid = format!("t{pi:02}_{ti:03}");
            let act = now - 86400 * 30 + (pi as u64) * 100 + (ti as u64) * 10;
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {pi:02}-{ti:03}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"claude-opus-4-6","at":act}));
            st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":act}));
        }
    }
    for si in 0..226usize {
        let pi = si % n_projs;
        let pid = format!("p{pi:02}");
        st.apply(&json!({"$":"RoomSet","id":format!("sw-{si}"),"name":format!("Swarm {si}"),"members":"","kind":"swarm","project":pid,"state":if si < 5 { "active" } else { "done" },"at":now - 300 - si as u64}));
    }
    let cur_settings = st.settings.len();
    for i in cur_settings..153_085 {
        st.settings.insert(format!("tok.t.filler{i:06}"), "1/100/200/0/50/0/1000/1/1".to_string());
    }

    let merged0 = merged_projects_in(&st, &[], &|_| false, &|_| String::new(), &|_| String::new(), "here", &[], &|_| String::new(), &|_| String::new());
    let cm = CachedMerged::from_merged(&merged0, &st, &[]);

    // Simulate 3 active threads in p00 jumping to the top after CachedMerged was built (typical live turn updates)
    for (k, ti) in [5usize, 40, 95].into_iter().enumerate() {
        let tid = format!("t00_{ti:03}");
        st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":now + 100 + k as u64}));
    }

    let hydrated = cm.hydrate(&st, &[]);
    let fresh = merged_projects_in(&st, &[], &|_| false, &|_| String::new(), &|_| String::new(), "here", &[], &|_| String::new(), &|_| String::new());
    assert_eq!(hydrated.len(), fresh.len());
    for (a, b) in hydrated.iter().zip(&fresh) {
        assert_eq!(a.key, b.key);
        let aids: Vec<&str> = a.threads.iter().map(|t| t.id.as_ref()).collect();
        let bids: Vec<&str> = b.threads.iter().map(|t| t.id.as_ref()).collect();
        assert_eq!(aids, bids, "hydrated thread order must match fresh merged_projects_in for {}", a.key);
    }

    let open = HashSet::new();
    let c = Ctx { hub: "h", now: now + 200, query: "", open: &open, selected: "t00_095" };
    let (s_comb, j_comb, _, _) = build_and_jump_cached_with_chats(&st, &hydrated, &Value::Null, &c, None, None, None);
    let s_solo = build(&st, &fresh, &Value::Null, &c);
    let j_solo = jump(&st, &fresh, &c);
    assert_eq!(s_comb, s_solo, "11.4k sections parity");
    assert_eq!(j_comb, j_solo, "11.4k jump parity");
}

#[test]
fn jump_special_indices_parity_with_old_specials_chats_and_saturation() {
    use crate::present::merged::{merged_projects_in, CachedMerged};

    let mut st = State::new();
    let now = 1_750_000_000u64;
    // 100 projects, 11,755 threads total, including old special threads buried at the very tail of large projects
    // and hundreds of settled + active CHATS threads.
    st.apply(&json!({"$":"ProjectCreated","id":crate::sidebar::CHATS,"title":"Quick Chats","root":"","at":now - 10_000_000}));
    for ci in 0..250u64 {
        let tid = format!("chat_{ci:03}");
        let act = now - 86400 * 60 + ci * 50;
        st.apply(&json!({"$":"ThreadCreated","id":tid,"project":crate::sidebar::CHATS,"title":format!("Chat {ci:03}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"claude-opus-4-6","at":act}));
        if ci < 230 {
            st.apply(&json!({"$":"ThreadSettled","thread":tid,"at":act + 1}));
        }
        if ci == 10 {
            st.apply(&json!({"$":"AskOpened","id":"ask-chat-10","thread":tid,"at":act + 2}));
        } else if ci == 20 {
            st.apply(&json!({"$":"ThreadPinned","thread":tid,"pinned":true,"at":act + 2}));
        }
    }
    let n_projs = 100usize;
    for pi in 0..n_projs {
        let pid = format!("p{pi:02}");
        st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {pi:02}"),"root":format!("/home/user/work/p{pi:02}"),"at":now - 10_000_000}));
        let count = if pi == 0 { 2_000 } else { 96 }; // ~11,504 project threads + 250 chats = 11,754 threads
        for ti in 0..count {
            let tid = format!("t{pi:02}_{ti:04}");
            // Deliberate ties on activity
            let act = now - 86400 * 90 + (pi as u64) * 500 + ((ti / 3) as u64) * 15;
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {pi:02}-{ti:04}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"claude-opus-4-6","at":act}));
            st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":act}));
            st.apply(&json!({"$":"ThreadSettled","thread":tid,"at":act + 1}));
            // Bury a few special (pinned / running / needs) threads at the VERY OLDEST end (ti == 0, 1)
            if ti == 0 && pi % 4 == 0 {
                st.apply(&json!({"$":"ThreadPinned","thread":tid,"pinned":true,"at":act + 2}));
            } else if ti == 1 && pi % 7 == 0 {
                st.apply(&json!({"$":"AskOpened","id":format!("ask-{pi}"),"thread":tid,"at":act + 2}));
            } else if ti == 2 && pi % 11 == 0 {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":act + 2}));
            }
        }
    }
    for si in 0..60usize {
        let pi = si % n_projs;
        let pid = format!("p{pi:02}");
        st.apply(&json!({"$":"RoomSet","id":format!("sw-{si}"),"name":format!("Swarm {si}"),"members":"","kind":"swarm","project":pid,"state":if si < 8 { "active" } else { "done" },"at":now - 500 - si as u64}));
    }

    let fresh = merged_projects_in(&st, &[], &|_| false, &|_| String::new(), &|_| String::new(), "here", &[], &|_| String::new(), &|_| String::new());
    let cm = CachedMerged::from_merged(&fresh, &st, &[]);
    let hydrated = cm.hydrate(&st, &[]);
    let open = HashSet::new();
    let c = Ctx { hub: "h", now, query: "", open: &open, selected: "t00_0000" };

    let (_, j_comb, _, _) = build_and_jump_cached_with_chats(&st, &hydrated, &Value::Null, &c, None, None, None);
    let j_solo = jump(&st, &fresh, &c);
    assert_eq!(j_comb, j_solo, "optimized jump with special_indices/cutoff/chats must match standalone jump identically");
    assert_eq!(j_comb.as_array().unwrap().len(), JUMP);

    // Benchmark standalone jump vs optimized jump_with_overrides (via perf_breakdown)
    let bd = perf_breakdown(&st, &hydrated, &Value::Null, &c, 20);
    eprintln!("JUMP_11K_BENCH (threads={} projs={}): {bd}", st.threads.len(), n_projs);
}

#[test]
fn hw_ttl_expiry_no_thundering_herd_and_missing_roots() {
    use std::sync::atomic::Ordering;

    // Wait briefly if another test's background hw worker is draining.
    for _ in 0..200 {
        if !HW_WORKER_INFLIGHT.load(Ordering::Acquire) && !HW_WARM_ALL_INFLIGHT.load(Ordering::Acquire) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    let expired_at = std::time::Instant::now().checked_sub(HW_TTL + std::time::Duration::from_secs(10)).unwrap();

    // Part A: When warm_hardware_cache_async is in flight (HW_WARM_ALL_INFLIGHT = true),
    // 101 expired entries must serve stale values immediately with 0 spawns and 0 pending inserts.
    let folders_a: Vec<String> = (0..101).map(|i| format!("/nonexistent-bp-hw-herd-a-{i}")).collect();
    {
        let mut m = hw_cache().write().unwrap_or_else(|e| e.into_inner());
        for (i, f) in folders_a.iter().enumerate() {
            m.insert(f.clone(), (expired_at, i % 2 == 0));
        }
    }
    HW_WARM_ALL_INFLIGHT.store(true, Ordering::Release);
    let spawns_before_a = HW_SPAWN_COUNT.load(Ordering::Relaxed);
    for (i, f) in folders_a.iter().enumerate() {
        assert_eq!(hardware(f), i % 2 == 0, "stale cached value must be served immediately");
    }
    let spawns_after_a = HW_SPAWN_COUNT.load(Ordering::Relaxed);
    HW_WARM_ALL_INFLIGHT.store(false, Ordering::Release);
    assert_eq!(
        spawns_after_a - spawns_before_a,
        0,
        "expired hardware() calls while HW_WARM_ALL_INFLIGHT is true must spawn 0 background tasks"
    );

    // Part B: Even when HW_WARM_ALL_INFLIGHT is false (e.g. standalone sidebar.sections / page),
    // 101 expired entries must coalesce onto at most 1 background worker (never 101 OS threads).
    let folders_b: Vec<String> = (0..101).map(|i| format!("/nonexistent-bp-hw-herd-b-{i}")).collect();
    {
        let mut m = hw_cache().write().unwrap_or_else(|e| e.into_inner());
        for (i, f) in folders_b.iter().enumerate() {
            m.insert(f.clone(), (expired_at, i % 3 == 0));
        }
    }
    let spawns_before_b = HW_SPAWN_COUNT.load(Ordering::Relaxed);
    for (i, f) in folders_b.iter().enumerate() {
        let _ = hardware(f);
        let _ = i;
    }
    let spawns_after_b = HW_SPAWN_COUNT.load(Ordering::Relaxed);
    assert!(
        spawns_after_b - spawns_before_b <= 2,
        "101 expired hardware() calls must coalesce onto a single worker (got {} spawns)",
        spawns_after_b - spawns_before_b
    );

    // Wait for worker to drain and verify refreshed timestamps are fresh.
    for _ in 0..400 {
        if !HW_WORKER_INFLIGHT.load(Ordering::Acquire) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    {
        let m = hw_cache().read().unwrap_or_else(|e| e.into_inner());
        for f in &folders_b {
            let (at, v) = m.get(f).copied().expect("refreshed entry must exist");
            assert!(at.elapsed() < HW_TTL, "coalesced worker must refresh {f}");
            assert!(!v, "nonexistent folder must refresh to false");
        }
    }

    // Part C: missing_hardware_roots detects cold folders and warm_hardware_cache populates them.
    let cold: Vec<String> = (0..3).map(|i| format!("/nonexistent-bp-hw-cold-{i}")).collect();
    let missing = missing_hardware_roots(cold.iter().map(String::as_str));
    assert_eq!(missing.len(), 3, "all 3 cold roots must be reported missing");
    warm_hardware_cache(&missing);
    let missing_after = missing_hardware_roots(cold.iter().map(String::as_str));
    assert!(missing_after.is_empty(), "warm_hardware_cache must populate all missing roots");
}

#[test]
fn bench_12k_remote_sections_and_jump_parity() {
    use crate::present::merged::{merged_projects_in, CachedMerged};

    let mut st = State::new();
    let mut far_st = State::new();
    let n_projs = 101usize;
    let n_threads_per = 115usize; // ~11,615 local + ~500 remote = 12,115 threads
    let now = 1_750_000_000u64;

    for pi in 0..n_projs {
        let pid = format!("p{pi:03}");
        let root = format!("/home/user/work/p{pi:03}");
        st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {pi:03}"),"root":root,"at":now - 10_000_000}));
        if pi < 4 {
            st.apply(&json!({"$":"SettingSet","key":format!("sidebar.pin.here/{pid}"),"value":(now - 1000 + pi as u64).to_string(),"at":now - 1000}));
        } else if pi < 16 {
            st.apply(&json!({"$":"SettingSet","key":format!("sidebar.visit.{pid}"),"value":(now - (pi as u64) * 3600).to_string(),"at":now - 1000}));
        }
        // Populate threads with varied recency (spread across projects so proj_order matters)
        let proj_age_offset = ((pi * 37) % n_projs) as u64 * 7200;
        for ti in 0..n_threads_per {
            let tid = format!("t{pi:03}_{ti:03}");
            let act = if ti < 8 {
                now - proj_age_offset - (ti as u64) * 900
            } else if ti < 25 {
                now - 5 * 86400 - proj_age_offset - (ti as u64) * 600
            } else {
                now - 25 * 86400 - (pi as u64) * 300 - (ti as u64) * 600
            };
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {pi:03}-{ti:03}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"claude-opus-4-6","at":act}));
            let turn_st = if pi < 4 && ti == 0 {
                "running"
            } else if pi < 2 && ti == 1 {
                "failed"
            } else {
                "completed"
            };
            st.apply(&json!({"$":"TurnChanged","thread":tid,"state":turn_st,"at":act}));
            if ti > 2 {
                st.apply(&json!({"$":"ThreadSettled","id":tid,"at":act + 10}));
            }
        }
        // Paired remote machine owns copies of the first 25 projects (500 remote threads total)
        if pi < 25 {
            let rpid = format!("link1~rp{pi:03}");
            far_st.apply(&json!({"$":"ProjectCreated","id":rpid,"title":format!("Project {pi:03}"),"root":format!("/Users/user/work/p{pi:03}"),"at":now - 10_000_000}));
            for rti in 0..20usize {
                let rtid = format!("link1~rt{pi:03}_{rti:02}");
                let act = now - 3600 - (pi as u64) * 400 - (rti as u64) * 1200;
                far_st.apply(&json!({"$":"ThreadCreated","id":rtid,"project":rpid,"title":format!("Remote {pi:03}-{rti:02}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"claude-opus-4-6","at":act}));
                far_st.apply(&json!({"$":"TurnChanged","thread":rtid,"state":if rti == 0 && pi < 2 { "failed" } else { "completed" },"at":act}));
                if rti > 0 {
                    far_st.apply(&json!({"$":"ThreadSettled","id":rtid,"at":act + 10}));
                }
            }
        }
    }
    // Hide one remote failed thread to exercise fj_overrides
    st.apply(&json!({"$":"SettingSet","key":"sidebar.hide.link1~rt000_00","value":now.to_string(),"at":now}));
    // 243 rooms (5 live swarms, 200 ended swarms, 38 regular rooms)
    for si in 0..243usize {
        let pi = si % n_projs;
        let pid = format!("p{pi:03}");
        if si < 5 {
            st.apply(&json!({"$":"RoomSet","id":format!("sw-{si}"),"name":format!("Live Swarm {si}"),"members":"","kind":"swarm","project":pid,"state":"active","at":now - 300}));
        } else if si < 205 {
            st.apply(&json!({"$":"RoomSet","id":format!("sw-{si}"),"name":format!("Ended Swarm {si}"),"members":"","kind":"swarm","project":pid,"state":"done","at":now - 86400 * 2 - si as u64 * 120}));
        } else {
            st.apply(&json!({"$":"RoomSet","id":format!("rm-{si}"),"name":format!("Room {si}"),"members":"","kind":"room","project":pid,"state":"active","at":now - 86400}));
        }
    }
    // Fill settings to ~162,581
    let cur_settings = st.settings.len();
    for i in cur_settings..162_581 {
        st.settings.insert(format!("tok.t.filler{i:06}"), "1/100/200/0/50/0/1000/1/1".to_string());
    }

    let far: Vec<(String, &State)> = vec![("mac-mini".to_string(), &far_st)];
    let roots: Vec<String> = st.projects.values().map(|p| p.root.clone()).collect();
    warm_hardware_cache(&roots);

    let merged = merged_projects_in(
        &st,
        &far,
        &|_| false,
        &|pid| {
            let num = pid.rsplit('p').next().unwrap_or(pid);
            format!("github.com/acme/repo-{num}")
        },
        &|_| String::new(),
        "desk",
        &[],
        &|_| String::new(),
        &|_| String::new(),
    );
    let cm = CachedMerged::from_merged(&merged, &st, &far);
    let hydrated = cm.hydrate(&st, &far);
    let open = HashSet::new();
    let c = Ctx { hub: "h", now, query: "", open: &open, selected: "t000_000" };

    // 100% parity check with remote projects + hidden remote thread + ended swarms
    let (s_comb, j_comb, g_comb) = build_and_jump_cached_with_groups(&st, &hydrated, &Value::Null, &c, None, None);
    let s_solo = build(&st, &merged, &Value::Null, &c);
    let j_solo = jump(&st, &merged, &c);
    let g_solo = move_targets(&st, &merged);
    assert_eq!(s_comb, s_solo, "12k remote combined sections must match standalone build");
    assert_eq!(j_comb, j_solo, "12k remote combined jump must match standalone jump");
    assert_eq!(g_comb, g_solo, "12k remote combined groupsTo must match standalone move_targets");

    let iters = 15usize;
    let t0 = std::time::Instant::now();
    for _ in 0..iters {
        std::hint::black_box(build_and_jump_cached_with_groups(&st, &hydrated, &Value::Null, &c, Some(Value::Null), Some(Value::Null)));
    }
    let sec_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let t1 = std::time::Instant::now();
    for _ in 0..iters {
        std::hint::black_box(build_and_jump_cached_with_groups(&st, &hydrated, &Value::Null, &c, None, None));
    }
    let sec_jump_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let t2 = std::time::Instant::now();
    for _ in 0..iters {
        let s = build(&st, &hydrated, &Value::Null, &c);
        let g = move_targets(&st, &hydrated);
        let j = jump(&st, &hydrated, &c);
        std::hint::black_box((s, g, j));
    }
    let separate_ms = t2.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    eprintln!(
        "BENCH_12K_REMOTE (threads={} settings={} projs={} rooms={}): sec_cached={sec_ms:.3}ms | single_pass_sec+jump+groups={sec_jump_ms:.3}ms | separate_sec+groups+jump={separate_ms:.3}ms | jump_delta={:.3}ms",
        st.threads.len() + far[0].1.threads.len(),
        st.settings.len(),
        st.projects.len(),
        st.rooms_nav.len(),
        sec_jump_ms - sec_ms
    );
}

#[test]
fn perf_jump_rev_invalidation_and_12k_sidebar_parity_bench() {
    let mut st = State::default();
    let now: u64 = 1_750_000_000;
    // 101 projects, 12,255 threads (~35% delegated task children), 243 rooms, bots, hidden runs & mail runs
    for pi in 0..101usize {
        let pid = format!("p{pi:03}");
        st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {pi:03}"),"root":format!("/home/user/p{pi:03}"),"at":now - 500_000 + pi as u64}));
    }
    st.apply(&json!({"$":"ThreadCreated","id":"t_bot","project":"","title":"Bub","env":"local","branch":"","worktree":"","provider":"claude","model":"opus","at":now - 100_000}));
    st.apply(&json!({"$":"BotSet","id":"bub","name":"Bub","thread":"t_bot","look":1,"persona":"","at":now - 100_000}));
    st.apply(&json!({"$":"ThreadCreated","id":"mailcoord-bub-1","project":"p000","title":"Mail","env":"local","branch":"","worktree":"","provider":"claude","model":"opus","at":now - 90_000}));
    st.apply(&json!({"$":"ThreadCreated","id":"run-bub-1","project":"p000","title":"Run","env":"local","branch":"","worktree":"","provider":"claude","model":"opus","at":now - 90_000}));
    st.apply(&json!({"$":"SettingSet","key":"mail.private.owner.mailcoord-bub-1","value":"bub","at":now - 90_000}));

    let mut task_n = 0usize;
    for i in 0..12_252usize {
        let tid = format!("t{i:05}");
        let pid = format!("p{:03}", i % 101);
        let at = now - (12_252 - i as u64) * 20;
        st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Task thread {i}"),"env":"local","branch":"main","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":at}));
        if i % 3 == 1 && i >= 101 {
            let parent = format!("t{:05}", i - 101);
            task_n += 1;
            st.apply(&json!({"$":"TaskDelegated","task":format!("tk-{task_n}"),"parent":parent,"child":tid,"depth":1,"provider":"claude","model":"sonnet","at":at}));
            st.apply(&json!({"$":"ThreadParentSet","id":tid,"parent":parent,"at":at}));
        }
        if i >= 12_230 {
            st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":at + 1}));
            if i >= 12_245 {
                st.apply(&json!({"$":"AskOpened","id":format!("ask-{i}"),"thread":tid,"kind":"approval","at":at + 2}));
            }
        }
    }
    for ri in 0..243usize {
        let rid = format!("rm-{ri:03}");
        if ri < 40 {
            let state = if ri < 10 { "active" } else { "done" };
            st.apply(&json!({"$":"RoomSet","id":rid,"name":format!("Swarm {ri}"),"kind":"swarm","project":format!("p{:03}", ri % 20),"state":state,"members":format!("thread:t{:05}", 12_000 + ri),"at":now - 200 + ri as u64}));
        } else {
            st.apply(&json!({"$":"RoomSet","id":rid,"name":format!("Room {ri}"),"kind":"room","project":"","state":"active","members":"","at":now - 200 + ri as u64}));
        }
    }

    let merged = crate::present::merged::merged_projects(&st, &[], &|_| false, &|_| String::new(), "", &[]);
    let cm = crate::present::merged::CachedMerged::from_merged(&merged, &st, &[]);
    let open = HashSet::new();
    let c = Ctx { hub: "h", now, query: "", open: &open, selected: "t12250" };

    // 1. Exact JSON parity: combined (using ProjFlags + special_indices + selected_idx) vs standalone build + jump
    let hydrated = cm.hydrate(&st, &[]);
    let (s_comb, j_comb, _, _) = build_and_jump_cached_with_chats(&st, &hydrated, &Value::Null, &c, None, None, None);
    let s_solo = build(&st, &merged, &Value::Null, &c);
    let j_solo = jump(&st, &merged, &c);
    assert_eq!(s_comb, s_solo, "12k combined sections must match standalone build byte-for-byte");
    assert_eq!(j_comb, j_solo, "12k combined jump must match standalone jump byte-for-byte");

    // 2. Verify jump_rev does NOT bump on non-jump mutations AND jump output is byte-for-byte identical
    let jump_before = jump(&st, &crate::present::merged::merged_projects(&st, &[], &|_| false, &|_| String::new(), "", &[]), &c);
    let jr0 = st.jump_rev;
    for ev in [
        json!({"$":"SettingSet","key":"autosettle.unread.t12200","value":"1","at":now + 1}),
        json!({"$":"SettingSet","key":"sidebar.folder.p000","value":"f1:Design","at":now + 1}),
        json!({"$":"SettingSet","key":"sidebar.folder_of.t12200","value":"f1","at":now + 1}),
        json!({"$":"SettingSet","key":"sidebar.attention","value":"off","at":now + 1}),
        json!({"$":"SettingSet","key":"project.pick.p000","value":"cpu:blue","at":now + 1}),
        json!({"$":"SettingSet","key":"ui.theme","value":"dark","at":now + 1}),
        json!({"$":"TurnQueued","thread":"t12200","msg":"m-q1","text":"hi","at":now + 2}),
        json!({"$":"QueueTaken","thread":"t12200","at":now + 3}),
        json!({"$":"ProviderSet","id":"t12200","provider":"codex","model":"gpt-5","at":now + 4}),
        json!({"$":"ThreadSnoozed","id":"t12200","until":now + 3600,"at":now + 5}),
        json!({"$":"ThreadUnsnoozed","id":"t12200","at":now + 6}),
        json!({"$":"RoomPosted","room":"rm-050","msg":"r1","from":"bub","text":"hello","at":now + 7}),
        json!({"$":"RoomDeleted","id":"rm-051","at":now + 8}),
        json!({"$":"MessagePosted","thread":"t_bot","msg":"mb1","role":"assistant","text":"done","at":now + 9}),
        json!({"$":"TurnChanged","thread":"t_bot","state":"running","at":now + 10}),
        json!({"$":"MessagePosted","thread":"mailcoord-bub-1","msg":"mm1","role":"assistant","text":"ok","at":now + 11}),
        json!({"$":"TurnChanged","thread":"run-bub-1","state":"running","at":now + 12}),
    ] {
        st.apply(&ev);
    }
    assert_eq!(st.jump_rev, jr0, "jump_rev must NOT bump on non-jump settings, non-fallback queues, non-swarm rooms, or bot/mail-run events");
    let jump_after_non_jump = jump(&st, &crate::present::merged::merged_projects(&st, &[], &|_| false, &|_| String::new(), "", &[]), &c);
    assert_eq!(jump_after_non_jump, jump_before, "jump output must be byte-for-byte identical after non-jump mutations");

    // 3. Verify jump_rev DOES bump on jump-affecting mutations
    let mut expect_bump = |label: &str, ev: Value| {
        let prev = st.jump_rev;
        st.apply(&ev);
        assert_ne!(st.jump_rev, prev, "jump_rev MUST bump on {label}");
    };
    expect_bump("fallback:held TurnQueued", json!({"$":"TurnQueued","thread":"t12200","msg":"fallback:held:1","text":"","at":now + 20}));
    expect_bump("QueueTaken clearing fallback:held", json!({"$":"QueueTaken","thread":"t12200","at":now + 21}));
    expect_bump("swarm RoomPosted", json!({"$":"RoomPosted","room":"rm-000","msg":"sw1","from":"bub","text":"hi","at":now + 22}));
    expect_bump("swarm RoomDeleted", json!({"$":"RoomDeleted","id":"rm-001","at":now + 23}));
    expect_bump("project thread TurnChanged", json!({"$":"TurnChanged","thread":"t12200","state":"running","at":now + 24}));
    expect_bump("sidebar.look setting", json!({"$":"SettingSet","key":"sidebar.look.t12200","value":(now + 25).to_string(),"at":now + 25}));

    // 4. Release benchmarks at 12,255 threads / ~4,050 tasks / 243 rooms
    let hydrated = cm.hydrate(&st, &[]);
    let sopts = crate::sidebar::Opts { hub: "h", now, selected: "t12250", open: &open, older_open: false, query: "" };
    let iters = 20usize;
    let t_plan = std::time::Instant::now();
    for _ in 0..iters {
        std::hint::black_box(crate::sidebar::plan_for_mode(&st, &sopts, false));
    }
    let plan_ms = t_plan.elapsed().as_secs_f64() * 1e3 / iters as f64;

    let breakdown = perf_breakdown(&st, &hydrated, &Value::Null, &c, iters);
    let t_sec = std::time::Instant::now();
    for _ in 0..iters {
        std::hint::black_box(build_and_jump_cached_with_chats(&st, &hydrated, &Value::Null, &c, Some(Value::Null), Some(Value::Null), Some(Value::Null)));
    }
    let sec_ms = t_sec.elapsed().as_secs_f64() * 1e3 / iters as f64;

    eprintln!(
        "PERF_12K_SIDEBAR_AND_JUMP (threads={} tasks={} projs={} rooms={}): sidebar.plan={plan_ms:.3}ms | sections={sec_ms:.3}ms | breakdown=({breakdown})",
        st.threads.len(), st.tasks.len(), st.projects.len(), st.rooms_nav.len()
    );
}
