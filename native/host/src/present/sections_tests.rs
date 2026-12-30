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

// ---- D11: visible or hidden ------------------------------------------------------------------------------------------------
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

// ---- the project page and Ctrl+K --------------------------------------------------------------------------------------------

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

// ---- finished threads: counted on the project's row, and the one on show listed under it -----------------------------------

// ---- #1186: "Only threads that need attention" (on by default) or every thread --------------------------------------------------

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

// ---- status labels and snoozing (the person, 2026-11-23) ----------------------------------------------------------------------------------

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
        (rows.iter().find(|p| p.name == "Alpha").unwrap().key.to_string(), rows.iter().find(|p| p.name == "Beta").unwrap().key.to_string())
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
fn rows_of(s: &State) -> Vec<MergedProject<'_>> { merged_projects(s, &[], &|_| false, &|_| String::new(), "desk", &[]) }
fn sets_of(s: &State, action: &str, value: &str, now: u64) -> Option<Vec<(String, String)>> { act(s, &rows_of(s), action, value, &json!({}), now).map(|a| a.sets) }
fn view_at(s: &State, open: &HashSet<String>, now: u64) -> Value { build(s, &rows_of(s), &Value::Null, &Ctx { now, ..ctx(open) }) }
fn apply_sets(s: &mut State, sets: &[(String, String)]) { for (k, v) in sets { assert!(s.apply(&set(k, v, NOW))); } }
/// A home that comes from a version without the list of unread results starts it empty; one that had the list keeps it.
#[tokio::test] async fn the_unread_list_starts_at_the_update_and_a_list_there_was_stays() {
    let now = crate::hub::now_ms() / 1000;
    let gate = || set(crate::present::fleet::prompts::BOT_TOOLS_GATE_KEY, "1", now - 9 * DAY);
    // what the home says of itself before the start, and the unread results it shows after it
    for (what, had, shown) in [("0.16.5", vec![], vec!["T new"]), ("0.17.0 or later", vec![gate()], vec!["T new", "T old"])] {
        let n = crate::net::peering::tests::node_extra("unread-since", false, false, None).await; let hub = n.hub.clone();
        let mut log = vec![pc("p1", "Proj", "/w/p", now - 30 * DAY), tc("old", "p1", now - 5 * DAY), turn("old", "completed", now - 5 * DAY), set("autosettle.output.old", "m1", now - 5 * DAY)];
        log.extend(had); hub.commit_many(&log).await.unwrap();
        begin_unread(&hub).await; crate::present::fleet::prompts::grandfather_existing_pairs(&hub).await;
        let since = hub.setting(UNREAD_SINCE).await;
        // the next start, and one after an answer: the list's start does not move
        begin_unread(&hub).await; assert_eq!(hub.setting(UNREAD_SINCE).await, since, "{what}: written once");
        hub.commit_many(&[tc("new", "p1", now + 60), turn("new", "completed", now + 60), set("autosettle.output.new", "m2", now + 60)]).await.unwrap();
        let s = st(&hub.store.all().iter().filter_map(|l| serde_json::from_str(l).ok()).collect::<Vec<Value>>());
        let open: HashSet<String> = ["sec:recent".to_string()].into(); let v = view_at(&s, &open, now + 120); let r = sec(&v, "recent");
        let mut un: Vec<&str> = r["rows"].as_array().unwrap().iter().filter(|x| x["unread"] == true).map(|x| x["title"].as_str().unwrap()).collect(); un.sort();
        assert_eq!(un, shown, "{what}");
        assert!(s.pebble.is_autosettle_unread("old"), "{what}: what settles by itself is as it was");
    }
    assert!(crate::state::fam::policy::lean_keeps(UNREAD_SINCE), "the sidebar is drawn from the lean state");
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
    assert_eq!((r["headAction"]["label"].as_str(), r["headAction"]["action"].as_str()), (Some("Mark all as read"), Some(MARK_ALL_READ)));
    assert!(sets_of(&s, MARK_ALL_READ, "*", NOW).is_none(), "one method of the hub (push.mark_all_read), not a list of settings");
    // the threads it marks: every unread one, in one action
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
    // the badge counts notifications no thread here stands for: the press is there while it is not 0, with every thread read, and with nothing finished at all
    { let mut read = st(&[pc("p1", "Proj", "/w/p", NOW - 30 * DAY), tc("t2", "p1", NOW - 3600), turn("t2", "completed", NOW - 3600), out("t2", "m2"), set("autosettle.read.t2", "m2", NOW - 40)]);
      let mut bare = st(&[pc("p1", "Proj", "/w/p", NOW - 30 * DAY)]);
      for s in [&mut read, &mut bare] {
          let rev = s.sidebar_rev; assert!(s.apply(&json!({"$":"PushSent","key":"k1","badge":160,"at":NOW}))); assert_ne!(s.sidebar_rev, rev, "drawn again");
          let rev = s.sidebar_rev; assert!(s.apply(&json!({"$":"PushSent","key":"k1","badge":160,"at":NOW}))); assert_eq!(s.sidebar_rev, rev, "the same badge changes nothing");
      }
      let v = view_at(&read, &none, NOW); let r = sec(&v, "recent");
      assert_eq!((r["title"].as_str(), r["count"].as_u64(), r["headAction"]["action"].as_str()), (Some("Recently finished"), Some(1), Some(MARK_ALL_READ)));
      let v = view_at(&bare, &none, NOW); let r = sec(&v, "recent");
      assert_eq!((r["kind"].as_str(), r["title"].as_str(), r["count"].as_u64(), r["tab"].as_str(), r["headAction"]["action"].as_str()), (Some("note"), Some("Unread"), Some(160), Some("focus"), Some(MARK_ALL_READ)));
      for s in [&mut read, &mut bare] { assert!(s.apply(&json!({"$":"PushCleared","keys":["k1"],"badge":0,"all":true,"at":NOW}))); }
      assert!(sec(&view_at(&read, &none, NOW), "recent")["headAction"].is_null()); assert!(!ids(&view_at(&bare, &none, NOW)).iter().any(|i| *i == "recent")); }
    // a full Focus (more than FOCUS_ROOM rows that ask): Unread is its head's one line, naming what is unread
    let mut evs = vec![pc("p1", "Proj", "/w/p", NOW - 30 * DAY), tc("t1", "p1", NOW - 5 * DAY), turn("t1", "completed", NOW - 5 * DAY), out("t1", "m1")];
    for i in 0..=FOCUS_ROOM { let id = format!("q{i}"); evs.push(tc(&id, "p1", NOW - 600)); evs.push(json!({"$":"PendingChanged","thread":id,"count":1,"at":NOW - 500})); }
    let full = st(&evs); let v = view_at(&full, &none, NOW); let r = sec(&v, "recent");
    assert!(sec(&v, "needs")["rows"].as_array().unwrap().len() > FOCUS_ROOM, "{:?}", ids(&v));
    assert_eq!((titles(r).len(), r["more"].as_u64(), r["summary"].as_str()), (0, Some(0), Some("T t1")), "shut, its rows are a press away: Focus fits one screen");
    let open: HashSet<String> = ["sec:recent".to_string()].into(); let v = view_at(&s, &open, NOW);
    assert_eq!(titles(sec(&v, "recent")), ["T t1", "T t2"], "unread first, then the newest"); assert_eq!((sec(&v, "recent")["title"].as_str(), sec(&v, "recent")["count"].as_u64(), sec(&v, "recent")["summary"].as_str(), sec(&v, "recent")["more"].as_u64()), (Some("Recently finished"), Some(2), Some("1 unread"), Some(0))); assert!(sec(&v, "recent")["rows"][1]["unread"].is_null());
}

#[test]
fn page_reused_matches_standalone_and_streams_ended_swarms() {
    let mut evs = vec![
        pc("p1", "Backplane", "/w/bp", NOW - 30 * DAY),
        pc("p2", "Other", "/w/other", NOW - 20 * DAY),
        set("sidebar.pin.w/bp", &NOW.to_string(), NOW),
    ];
    // 100 ended swarms (mix of done and stopped)
    for i in 0..100u64 {
        let rid = format!("sw_end_{i:03}");
        let tid = format!("sw_end_t_{i:03}");
        evs.push(tc(&tid, "p1", NOW - 10_000 - i * 10));
        evs.push(json!({"$":"RoomSet","id":rid,"name":format!("Swarm {i:03}"),"kind":"swarm","project":"p1","state":if i % 2 == 0 { "done" } else { "stopped" },"members":format!("thread:{tid}"),"at":NOW - 5_000 - i * 10}));
    }
    // 2 live swarms (1 running, 1 settled)
    evs.push(tc("sw_live_t1", "p1", NOW - 100));
    evs.push(turn("sw_live_t1", "running", NOW - 50));
    evs.push(json!({"$":"RoomSet","id":"sw_live_1","name":"Live Swarm","kind":"swarm","project":"p1","state":"active","members":"thread:sw_live_t1","at":NOW - 50}));
    evs.push(tc("sw_live_t2", "p1", NOW - 300));
    evs.push(turn("sw_live_t2", "completed", NOW - 250));
    evs.push(json!({"$":"RoomSet","id":"sw_live_2","name":"Settled Swarm","kind":"swarm","project":"p1","state":"active","members":"thread:sw_live_t2","at":NOW - 250}));
    evs.push(set("sidebar.swarm.settled.sw_live_2", &(NOW - 200).to_string(), NOW - 200));
    // Running, needs, recent, and 50 done threads
    evs.push(tc("t_run", "p1", NOW - 20));
    evs.push(turn("t_run", "running", NOW - 10));
    evs.push(tc("t_need", "p1", NOW - 30));
    evs.push(json!({"$":"PendingChanged","thread":"t_need","count":1,"at":NOW - 25}));
    evs.push(tc("t_idle", "p1", NOW - 40));
    for i in 0..50u64 {
        let tid = format!("t_done_{i:03}");
        evs.push(tc(&tid, "p1", NOW - 1000 - i * 5));
        evs.push(turn(&tid, "completed", NOW - 1000 - i * 5));
    }
    let s = st(&evs);
    let rows = rows_of(&s);
    let key = rows.iter().find(|r| r.here.as_deref() == Some("p1")).unwrap().key.clone();
    let open = HashSet::new();
    let c = Ctx { hub: "h", now: NOW, query: "", open: &open, selected: "" };

    for done_open in [false, true] {
        let standalone = page(&s, &rows, &key, &c, done_open);
        let (_, _, _, _, reused_opt) = build_and_jump_cached_with_page(&s, &rows, &Value::Null, &c, Some(Value::Null), Some(Value::Null), None, Some((&key, done_open)));
        let reused = reused_opt.expect("page_req should return Some(page)");
        assert_eq!(reused, standalone, "reused page must be 100% identical to standalone page (done_open={done_open})");

        let done_sec = reused["sections"].as_array().unwrap().iter().find(|x| x["id"] == "done").unwrap();
        // 1 settled live swarm + 100 ended swarms + 50 done threads + 1 completed sw_live_t2 = 152
        assert_eq!(done_sec["count"].as_u64(), Some(152));
        let done_rows = done_sec["rows"].as_array().unwrap();
        if !done_open {
            assert!(done_rows.is_empty(), "done_open=false must emit zero rows");
        } else {
            assert_eq!(done_rows.len(), PAGE, "done_open=true must cap at PAGE");
            // First row is settled live swarm, then newest ended swarms in descending `last` order
            assert_eq!(done_rows[0]["id"], "h|sw_live_2");
            assert_eq!(done_rows[1]["id"], "h|sw_end_000");
            assert_eq!(done_rows[2]["id"], "h|sw_end_001");
        }
    }
}

#[test]
fn swarm_rev_skip_and_pebble_sidebar_lookups_parity() {
    let mut s = State::new();
    s.lean = true;
    let open = HashSet::new();
    let render = |st: &State| -> (Value, Value) {
        let rows = merged_projects(st, &[], &|_| false, &|_| String::new(), "desk", &[]);
        let c = Ctx { hub: "h", now: NOW, query: "", open: &open, selected: "" };
        let (sec, jmp, _, _, _) = build_and_jump_cached_with_page(st, &rows, &Value::Null, &c, None, None, None, None);
        (sec, jmp)
    };
    let assert_event_parity = |st: &mut State, ev: &Value, expect_sb_bump: Option<bool>, expect_jp_bump: Option<bool>, label: &str| {
        let (sec_before, jmp_before) = render(st);
        let (sr0, jr0) = (st.sidebar_rev, st.jump_rev);
        assert!(st.apply(ev), "{label}: apply failed");
        let sb_bumped = st.sidebar_rev != sr0;
        let jp_bumped = st.jump_rev != jr0;
        let (sec_after, jmp_after) = render(st);
        if !sb_bumped {
            assert_eq!(sec_before, sec_after, "{label}: sidebar_rev did not bump but sections::build changed!");
        }
        if !jp_bumped {
            assert_eq!(jmp_before, jmp_after, "{label}: jump_rev did not bump but sections::jump changed!");
        }
        if let Some(exp) = expect_sb_bump {
            assert_eq!(sb_bumped, exp, "{label}: unexpected sidebar_rev bump={sb_bumped}");
        }
        if let Some(exp) = expect_jp_bump {
            assert_eq!(jp_bumped, exp, "{label}: unexpected jump_rev bump={jp_bumped}");
        }
    };

    // Setup project + live swarm with 3 members
    for e in [
        pc("p1", "Board", "/w/acme/board", NOW - 1000),
        tc("m1", "p1", NOW - 500),
        tc("m2", "p1", NOW - 490),
        tc("m3", "p1", NOW - 480),
        json!({"$":"RoomSet","id":"rsw","name":"Swarm 1","kind":"swarm","state":"active","project":"p1","members":"thread:m1\nthread:m2\nthread:m3","at":NOW-400}),
        turn("m1", "running", NOW - 300),
        turn("m2", "running", NOW - 290),
        set("summary.m1", "Working on schematic", NOW - 280),
        set("summary.m2", "Checking BOM", NOW - 270),
    ] {
        assert!(s.apply(&e), "{e}");
    }

    // 1. Healthy swarm with 2 running members: m2 finishes -> both sidebar_rev and jump_rev bump (m2 is listed in Ctrl+K jump!)
    assert_event_parity(&mut s, &turn("m2", "completed", NOW - 200), Some(true), Some(true), "healthy swarm 2->1 working");
    // 2. m2 starts again -> both sidebar_rev and jump_rev bump
    assert_event_parity(&mut s, &turn("m2", "running", NOW - 190), Some(true), Some(true), "healthy swarm 1->2 working");
    // 3. MessagePosted(assistant) on shadowed / unchanged-detail live swarm member (after initial output): NEITHER sidebar_rev NOR jump_rev bumps!
    assert!(s.apply(&json!({"$":"MessagePosted","thread":"m3","msg":"a0","role":"assistant","text":"init","at":NOW-175})));
    assert_event_parity(&mut s, &json!({"$":"MessagePosted","thread":"m3","msg":"a1","role":"assistant","text":"background","at":NOW-170}), Some(false), Some(false), "swarm member shadowed assistant post");
    // 4. WorkSet bg on running m2: monitoring false->true bumps sidebar_rev, NOT jump_rev (m2 is already running and swarm is already running)!
    assert_event_parity(&mut s, &json!({"$":"WorkSet","thread":"m2","kind":"bg","rows":"b1\trunning","at":NOW-160}), Some(true), Some(false), "swarm bg 0->1 on running member");
    // 5. WorkSet bg on running m1 while m2 already monitors: monitoring stays true -> NEITHER sidebar_rev NOR jump_rev bumps!
    assert_event_parity(&mut s, &json!({"$":"WorkSet","thread":"m1","kind":"bg","rows":"b2\trunning","at":NOW-150}), Some(false), Some(false), "swarm bg 1->2 on running member");
    // 6. WorkSet bg on running m1 updated to different running cmd: owns_work unchanged -> NEITHER bumps!
    assert_event_parity(&mut s, &json!({"$":"WorkSet","thread":"m1","kind":"bg","rows":"b3\trunning","at":NOW-145}), Some(false), Some(false), "swarm bg cmd churn");
    // 7. Clear bg on running m1 while m2 still monitors -> NEITHER bumps!
    assert_event_parity(&mut s, &json!({"$":"WorkSet","thread":"m1","kind":"bg","rows":"","at":NOW-105}), Some(false), Some(false), "swarm bg 2->1");
    // 8. Clear bg on running m2 -> monitoring true->false bumps sidebar_rev, NOT jump_rev (still running)!
    assert_event_parity(&mut s, &json!({"$":"WorkSet","thread":"m2","kind":"bg","rows":"","at":NOW-104}), Some(true), Some(false), "swarm bg 1->0 while running");
    // 9. WorkSet bg on IDLE m3 -> monitoring false->true AND m3 changes idle->monitoring in jump -> BOTH bump!
    assert_event_parity(&mut s, &json!({"$":"WorkSet","thread":"m3","kind":"bg","rows":"b4\trunning","at":NOW-103}), Some(true), Some(true), "swarm bg on idle member");
    // 10. Clear bg on m3 -> BOTH bump!
    assert_event_parity(&mut s, &json!({"$":"WorkSet","thread":"m3","kind":"bg","rows":"","at":NOW-102}), Some(true), Some(true), "swarm bg clear on idle member");

    // 11. PebbleIndex sparse sidebar.* + thread.tree.* incremental vs rebuild parity
    for e in [
        set("sidebar.pin.p1", &(NOW - 50).to_string(), NOW - 50),
        set("sidebar.visit.p1", &(NOW - 40).to_string(), NOW - 40),
        set("sidebar.fold.p1", &(NOW - 30).to_string(), NOW - 30),
        set("sidebar.wait.p1", &format!("fab|{}|{}", NOW - 20, NOW + 86400), NOW - 20),
        set("sidebar.group.of.p1", "folder:/w/acme", NOW - 15),
        set("sidebar.swarm.settled.rsw", &(NOW - 10).to_string(), NOW - 10),
        set("thread.tree.m1", "1", NOW - 5),
    ] {
        assert!(s.apply(&e), "{e}");
    }
    let (sec_inc, jmp_inc) = render(&s);
    let plan_inc = crate::sidebar::plan_for_mode(&s, &crate::sidebar::Opts { hub: "h", now: NOW, selected: "", open: &open, older_open: false, query: "" }, false).ids().into_iter().map(str::to_string).collect::<Vec<_>>();
    let mut s_reb = s.clone();
    s_reb.rebuild_pebble_index();
    let (sec_reb, jmp_reb) = render(&s_reb);
    let plan_reb = crate::sidebar::plan_for_mode(&s_reb, &crate::sidebar::Opts { hub: "h", now: NOW, selected: "", open: &open, older_open: false, query: "" }, false).ids().into_iter().map(str::to_string).collect::<Vec<_>>();
    assert_eq!(sec_inc, sec_reb, "sections incremental vs rebuild parity");
    assert_eq!(jmp_inc, jmp_reb, "jump incremental vs rebuild parity");
    assert_eq!(plan_inc, plan_reb, "sidebar plan incremental vs rebuild parity");
}

#[test]
fn attention_off_every_mode_enrich_cache_and_move_targets_parity() {
    let mut s = State::new();
    s.lean = true;
    let now = NOW;
    s.apply(&set("sidebar.attention", "off", now - 1000));
    s.apply(&pc("p1", "Alpha", "/w/acme/alpha", now - 900));
    s.apply(&pc("p2", "Beta", "/w/acme/beta", now - 800));
    s.apply(&set("sidebar.pin.desk/p1", &(now - 700).to_string(), now - 700));
    s.apply(&set("sidebar.fold.desk/p2", &(now - 600).to_string(), now - 600));

    // Create PAGE + 15 active threads in p1, with 3 pinned in reverse order + 10 done threads
    for i in 0..(PAGE as u64 + 15) {
        let tid = format!("a{i:03}");
        let at = now - 50 - i * 10;
        s.apply(&tc(&tid, "p1", at));
        s.apply(&json!({"$":"MessagePosted","thread":tid,"msg":format!("m{i}"),"role":"assistant","text":format!("Done step {i}. See PR #{i} and commit `a1b2c3d4e5f`.\nShould I proceed?"),"at":at}));
    }
    // Pin a065 (pinned_at=100), a060 (pinned_at=50), a070 (pinned_at=75) -> must appear first in order a060, a070, a065!
    s.apply(&json!({"$":"ThreadPinned","id":"a065","pinned":true,"at":100}));
    s.apply(&json!({"$":"ThreadPinned","id":"a060","pinned":true,"at":50}));
    s.apply(&json!({"$":"ThreadPinned","id":"a070","pinned":true,"at":75}));

    for i in 0..10u64 {
        let tid = format!("d{i:03}");
        let at = now - 5000 - i * 10;
        s.apply(&tc(&tid, "p1", at));
        s.apply(&turn(&tid, "completed", at));
        s.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at}));
    }

    // Folded project p2 has 5 active + 3 done threads
    for i in 0..5u64 {
        let tid = format!("b{i:03}");
        s.apply(&tc(&tid, "p2", now - 200 - i * 10));
    }
    for i in 0..3u64 {
        let tid = format!("bd{i:03}");
        s.apply(&tc(&tid, "p2", now - 3000 - i * 10));
        s.apply(&turn(&tid, "completed", now - 3000 - i * 10));
        s.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":now - 3000 - i * 10}));
    }

    // Remote machine registry entry for p1 (tests ProjectMoveTargets parity!)
    let reg = vec![RegProject {
        key: "desk/p1".into(),
        name: "Alpha".into(),
        origin: String::new(),
        machines: vec![RegMachine { machine: "mac-mini".into(), id: "L1~p1".into(), folder: "/w/acme/alpha".into(), seen: now - 30 }],
        threads: vec![RegThread { machine: "mac-mini".into(), id: "L1~rt1".into(), title: "Remote 1".into(), status: "done".into(), activity: now - 40, pinned: false }],
    }];
    let rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &reg);

    // 1. Unfolded pinned p1 + folded p2 (selected = "")
    let open = HashSet::new();
    let c = Ctx { hub: "h", now, query: "", open: &open, selected: "" };
    let v1 = build(&s, &rows, &Value::Null, &c);
    let v2 = build(&s, &rows, &Value::Null, &c);
    assert_eq!(v1, v2, "cold vs warm EnrichCache must produce 100% identical JSON");

    let p1_row = sec(&v1, "pinned")["rows"].as_array().unwrap().iter().find(|r| r["nav"] == "desk/p1").unwrap();
    let p1_ths = p1_row["threads"].as_array().unwrap();
    assert_eq!(p1_ths.len(), PAGE);
    // Pinned threads must be first in ascending pinned_at order: a060 (50), a070 (75), a065 (100), then newest unpinned a000!
    assert_eq!(p1_ths[0]["id"], "h|a060");
    assert_eq!(p1_ths[1]["id"], "h|a070");
    assert_eq!(p1_ths[2]["id"], "h|a065");
    assert_eq!(p1_ths[3]["id"], "h|a000");
    assert_eq!(p1_row["doneCount"], 11); // 10 local done + 1 remote done
    assert_eq!(p1_row["doneOpen"], false);
    assert!(p1_row["done"].as_array().unwrap().is_empty());
    // Verify move_machine submenu built by ProjectMoveTargets matches exact structure (including dim/note)
    let menu = p1_ths[0]["menu"].as_array().unwrap();
    let mv = menu.iter().find(|m| m["id"] == "move_machine").expect("move_machine submenu present");
    let sub = mv["sub"].as_array().unwrap();
    assert_eq!(sub.len(), 1);
    assert_eq!(sub[0]["id"], "machine");
    assert_eq!(sub[0]["label"], "mac-mini");
    assert_eq!(sub[0]["action"], "row-move-machine");
    assert_eq!(sub[0]["value"], "h|a060\u{1f}L1");
    assert_eq!(sub[0]["note"], "Offline — will queue until back");

    // a move that has no answer yet can be cancelled there
    { let mut s2 = s.clone(); s2.apply(&json!({"$":"SettingSet","key":"thread.moving.a060","value":json!({"move_id":"mv1","link":"L1","name":"mac-mini"}).to_string(),"at":now}));
      let menu = |s: &State| { let rows = merged_projects(s, &[], &|_| false, &|_| String::new(), "desk", &reg); let v = build(s, &rows, &Value::Null, &c); let r = sec(&v, "pinned")["rows"].as_array().unwrap().iter().find(|r| r["nav"] == "desk/p1").unwrap().clone(); r["threads"][0]["menu"].as_array().unwrap().iter().find(|m| m["id"] == "move_machine").unwrap()["sub"].as_array().unwrap().clone() };
      let sub = menu(&s2); assert_eq!((sub.len(), &sub[1]["label"], &sub[1]["value"], &sub[1]["action"]), (2, &json!("Cancel the move to mac-mini"), &json!("h|a060\u{1f}@cancel"), &json!("row-move-machine")));
      s2.apply(&json!({"$":"SettingSet","key":"thread.moving.a060","value":"","at":now})); assert_eq!(menu(&s2).len(), 1); }

    // Verify folded p2 keeps its counts (`under` = 5 + 3 = 8) and emits 0 rows
    let p2_row = sec(&v1, "active")["rows"].as_array().unwrap().iter().find(|r| r["nav"] == "desk/p2").unwrap();
    assert_eq!(p2_row["folded"], true);
    assert_eq!(p2_row["under"], 8);
    assert!(p2_row["threads"].as_array().unwrap().is_empty());

    // 2. Selected done thread in folded p2 unfolds p2 and promotes selected done thread into active rows!
    let c_sel = Ctx { hub: "h", now, query: "", open: &open, selected: "bd001" };
    let v_sel = build(&s, &rows, &Value::Null, &c_sel);
    let p2_sel = sec(&v_sel, "active")["rows"].as_array().unwrap().iter().find(|r| r["nav"] == "desk/p2").unwrap();
    assert_eq!(p2_sel["folded"], false);
    assert!(p2_sel["threads"].as_array().unwrap().iter().any(|t| t["id"] == "h|bd001"));
    assert_eq!(p2_sel["doneCount"], 2);

    // 3. Opening `proj-done:desk/p1` materializes done rows
    let open_done: HashSet<String> = ["proj-done:desk/p1".to_string()].into();
    let c_done = Ctx { hub: "h", now, query: "", open: &open_done, selected: "" };
    let v_done = build(&s, &rows, &Value::Null, &c_done);
    let p1_done = sec(&v_done, "pinned")["rows"].as_array().unwrap().iter().find(|r| r["nav"] == "desk/p1").unwrap();
    assert_eq!(p1_done["doneOpen"], true);
    assert_eq!(p1_done["done"].as_array().unwrap().len(), 11);

    // 4. EnrichCache invalidation: updating a thread's reply immediately updates `detail` and `next`!
    s.apply(&json!({"$":"MessagePosted","thread":"a000","msg":"m_new","role":"assistant","text":"Updated answer with commit `deadbeef123`.\nNo question here.","at":now - 10}));
    let rows2 = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &reg);
    let v_upd = build(&s, &rows2, &Value::Null, &c);
    let p1_upd = sec(&v_upd, "pinned")["rows"].as_array().unwrap().iter().find(|r| r["nav"] == "desk/p1").unwrap();
    let a000_upd = p1_upd["threads"].as_array().unwrap().iter().find(|t| t["id"] == "h|a000").unwrap();
    assert!(a000_upd["detail"].as_str().unwrap().contains("Updated answer"), "got: {}", a000_upd["detail"]);
    assert_eq!(a000_upd["next"], "");
    assert_eq!(a000_upd["refs"][0]["label"], "deadbee");
}

#[test]
fn cached_merged_hydrate_and_swarm_cache_match_fresh_sections_and_jump_byte_for_byte() {
    let now = NOW;
    let mut s = st(&[
        pc("p1", "Alpha", "/r/a", now - 5000),
        pc("p2", "Beta", "/r/b", now - 4000),
        tc("t1", "p1", now - 100),
        tc("t2", "p1", now - 200),
        tc("t3", "p2", now - 300),
        json!({"$":"RoomSet","id":"r_live","name":"Live Swarm","kind":"swarm","project":"p1","state":"active","threads":["t2"],"at":now - 90}),
        json!({"$":"RoomSet","id":"r_done_new","name":"Done Recent","kind":"swarm","project":"p2","state":"done","threads":["t3"],"at":now - 120}),
        json!({"$":"RoomSet","id":"r_done_old","name":"Done Old","kind":"swarm","project":"p2","state":"done","threads":[],"at":now - 20 * 86400}),
    ]);
    let fresh_rows = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let cm = crate::present::merged::CachedMerged::from_merged(&fresh_rows, &s, &[]);
    // Mutate activity so hydrate re-orders a thread and refreshes live fields
    s.apply(&json!({"$":"MessagePosted","thread":"t3","msg":"m1","role":"user","text":"hi","at":now - 10}));
    let fresh_after = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let hydrated = cm.hydrate(&s, &[]);
    let open: HashSet<String> = HashSet::new();
    let c = Ctx { hub: "h", now, query: "", open: &open, selected: "t1" };
    let (sec_fresh, jump_fresh) = build_and_jump(&s, &fresh_after, &Value::Null, &c);
    let (sec_hyd, jump_hyd) = build_and_jump(&s, &hydrated, &Value::Null, &c);
    assert_eq!(serde_json::to_string(&sec_hyd).unwrap(), serde_json::to_string(&sec_fresh).unwrap());
    assert_eq!(serde_json::to_string(&jump_hyd).unwrap(), serde_json::to_string(&jump_fresh).unwrap());
    // Also verify cached-jump path (`need_all_ended = false`) produces byte-identical sections
    let (sec_no_jump, _, _, _) = build_and_jump_cached_with_chats(&s, &hydrated, &Value::Null, &c, Some(Value::Null), Some(Value::Null), None);
    assert_eq!(serde_json::to_string(&sec_no_jump).unwrap(), serde_json::to_string(&sec_fresh).unwrap());
    // Also verify sidebar.cut / carry.wait on hidden runs & non-interrupted threads skip sidebar_rev with byte-identical sections & jump
    let (sr0, jr0) = (s.sidebar_rev, s.jump_rev);
    s.apply(&json!({"$":"SettingSet","key":"sidebar.cut.mailcoord-b1-1","value":"1","at":now - 5}));
    s.apply(&json!({"$":"SettingSet","key":"carry.wait.mailcoord-b1-1","value":"1","at":now - 4}));
    s.apply(&json!({"$":"SettingSet","key":"sidebar.cut.t1","value":"1","at":now - 3}));
    s.apply(&json!({"$":"SettingSet","key":"carry.wait.t1","value":"1","at":now - 2}));
    assert_eq!((s.sidebar_rev, s.jump_rev), (sr0, jr0));
    let fresh_cut = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let (sec_cut, jump_cut) = build_and_jump(&s, &fresh_cut, &Value::Null, &c);
    assert_eq!(serde_json::to_string(&sec_cut).unwrap(), serde_json::to_string(&sec_fresh).unwrap());
    assert_eq!(serde_json::to_string(&jump_cut).unwrap(), serde_json::to_string(&jump_fresh).unwrap());
}

#[test]
fn jump_rev_skip_parity_turn_pending_and_room_posted() {
    let mut s = State::new();
    s.lean = true;
    let open = HashSet::new();
    let render_jump = |st: &State| -> Value {
        let rows = merged_projects(st, &[], &|_| false, &|_| String::new(), "desk", &[]);
        let c = Ctx { hub: "h", now: NOW, query: "", open: &open, selected: "" };
        jump(st, &rows, &c)
    };
    let assert_jump_parity = |st: &mut State, ev: &Value, expect_bump: bool, label: &str| {
        let before = render_jump(st);
        let jr0 = st.jump_rev;
        assert!(st.apply(ev), "{label}: apply failed");
        let bumped = st.jump_rev != jr0;
        let after = render_jump(st);
        if !bumped {
            assert_eq!(before, after, "{label}: jump_rev did not bump but sections::jump changed!");
        }
        assert_eq!(bumped, expect_bump, "{label}: unexpected jump_rev bump={bumped}");
    };

    for e in [
        pc("p1", "Board", "/w/acme/board", NOW - 1000),
        tc("t1", "p1", NOW - 500),
        tc("t_scratch", crate::sidebar::SCRATCH, NOW - 490),
        tc("sw_chat1", crate::sidebar::CHATS, NOW - 470),
        tc("sw_chat2", crate::sidebar::CHATS, NOW - 460),
        json!({"$":"RoomSet","id":"rsw","name":"ChatSwarm","kind":"swarm","state":"active","project":"p1","members":"thread:sw_chat1\nthread:sw_chat2","at":NOW - 450}),
        turn("sw_chat1", "running", NOW - 400),
        turn("sw_chat2", "running", NOW - 390),
    ] {
        assert!(s.apply(&e), "{e}");
    }

    // 1. PendingChanged 0->1 bumps jump_rev; 1->2 and 2->1 skip jump_rev with byte-identical jump!
    assert_jump_parity(&mut s, &json!({"$":"PendingChanged","thread":"t1","count":1,"at":NOW - 300}), true, "pending 0->1");
    assert_jump_parity(&mut s, &json!({"$":"PendingChanged","thread":"t1","count":2,"at":NOW - 299}), false, "pending 1->2");
    assert_jump_parity(&mut s, &json!({"$":"PendingChanged","thread":"t1","count":1,"at":NOW - 298}), false, "pending 2->1");
    assert_jump_parity(&mut s, &json!({"$":"PendingChanged","thread":"t1","count":0,"at":NOW - 297}), true, "pending 1->0");

    // 2. TurnChanged on scratch non-swarm thread skips jump_rev with byte-identical jump!
    assert_jump_parity(&mut s, &turn("t_scratch", "running", NOW - 290), false, "scratch thread running");
    assert_jump_parity(&mut s, &turn("t_scratch", "completed", NOW - 289), false, "scratch thread completed");

    // 3. TurnChanged on live swarm member excluded from JumpKind::Thread/Chat (CHATS swarm member):
    //    sw_chat2 completes while sw_chat1 stays running -> swarm_jump_state unchanged -> skips jump_rev!
    assert_jump_parity(&mut s, &turn("sw_chat2", "completed", NOW - 280), false, "chat swarm 2->1 working");
    assert_jump_parity(&mut s, &turn("sw_chat2", "running", NOW - 279), false, "chat swarm 1->2 working");
    //    sw_chat2 fails -> has_need_factor changes false->true -> MUST bump jump_rev!
    assert_jump_parity(&mut s, &turn("sw_chat2", "failed", NOW - 278), true, "chat swarm member failed");

    // 4. RoomPosted in swarm room: at <= prev_last skips jump_rev; at > prev_last bumps jump_rev!
    assert_jump_parity(&mut s, &json!({"$":"RoomPosted","room":"rsw","id":"rp1","from":"person","text":"hi","at":NOW - 200}), true, "room post advances last");
    assert_jump_parity(&mut s, &json!({"$":"RoomPosted","room":"rsw","id":"rp2","from":"person","text":"old","at":NOW - 250}), false, "room post older than last");
}

#[test]
fn proj_facts_cache_and_lazy_hydrate_parity_all_modes() {
    let _guard = proj_row_cache_test_lock();
    clear_proj_row_cache();
    set_proj_row_cache_disabled(false);

    let mut s = State::new();
    s.lean = true;
    let mut far_s = State::new();
    far_s.lean = true;
    for e in [
        pc("p_run", "Alpha", "/w/acme/alpha", NOW - 5000),
        pc("p_old1", "Beta", "/w/acme/beta", NOW - 30 * 86400),
        pc("p_old2", "Gamma", "/w/acme/gamma", NOW - 40 * 86400),
        pc("p_sw", "SwarmProj", "/w/acme/sw", NOW - 4000),
        // Active/needs/unread/pinned threads in p_run
        tc("t_run", "p_run", NOW - 300),
        turn("t_run", "running", NOW - 200),
        tc("t_ask", "p_run", NOW - 400),
        json!({"$":"PendingChanged","thread":"t_ask","count":1,"at":NOW - 350}),
        tc("t_unr", "p_run", NOW - 600),
        turn("t_unr", "completed", NOW - 550),
        json!({"$":"SettingSet","key":"autosettle.output.t_unr","value":"done","at":NOW - 550}),
        // Old settled + 1 pinned thread in p_old1
        tc("t_pin", "p_old1", NOW - 25 * 86400),
        json!({"$":"ThreadPinned","id":"t_pin","pinned":true,"at":NOW - 24 * 86400}),
        tc("t_old1_a", "p_old1", NOW - 28 * 86400),
        turn("t_old1_a", "completed", NOW - 28 * 86400),
        json!({"$":"ThreadSettled","id":"t_old1_a","manual":true,"at":NOW - 28 * 86400}),
        // Plain old settled threads in p_old2 (20 threads to exercise ProjRowCache + ProjFactsCache)
        // Swarm in p_sw
        tc("t_sw1", "p_sw", NOW - 1000),
        json!({"$":"RoomSet","id":"r_sw1","name":"Swarm1","kind":"swarm","state":"active","project":"p_sw","members":"thread:t_sw1","at":NOW - 900}),
        turn("t_sw1", "running", NOW - 800),
        // Order wait on p_old1
        json!({"$":"SettingSet","key":"order.state.t_old1_a","value":format!("placed|{}", NOW - 2 * 86400),"at":NOW - 2 * 86400}),
    ] {
        assert!(s.apply(&e), "{e}");
    }
    for i in 0..20u64 {
        let tid = format!("t_old2_{i}");
        let at = NOW - 35 * 86400 - i * 100;
        assert!(s.apply(&tc(&tid, "p_old2", at)));
        assert!(s.apply(&turn(&tid, "completed", at + 10)));
        assert!(s.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at + 20})));
    }
    // Remote project in far_s
    assert!(far_s.apply(&pc("fp1", "RemoteOnly", "/w/remote/r1", NOW - 2000)));
    assert!(far_s.apply(&tc("ft1", "fp1", NOW - 1000)));
    assert!(far_s.apply(&turn("ft1", "running", NOW - 900)));

    let assert_full_parity = |st: &State, far: &[(String, &State)], cm: &crate::present::merged::CachedMerged, open: &HashSet<String>, query: &str, selected: &str, page_req: Option<(&str, bool)>, label: &str| {
        let c = Ctx { hub: "h", now: NOW, query, open, selected };
        // Reference: uncached + fresh merged_projects
        set_proj_row_cache_disabled(true);
        let fresh_rows = merged_projects(st, far, &|_| false, &|_| String::new(), "desk", &[]);
        let (sec_ref, jmp_ref, grp_ref, ch_ref, pg_ref) = build_and_jump_cached_with_page(st, &fresh_rows, &Value::Null, &c, None, None, None, page_req);
        set_proj_row_cache_disabled(false);

        // Cached + eager hydrate (2 passes so ProjRowCache + ProjFactsCache are both warm)
        let eager_rows = cm.hydrate(st, far);
        let _ = build_and_jump_cached_with_page(st, &eager_rows, &Value::Null, &c, None, None, None, page_req);
        let (sec_eager, jmp_eager, grp_eager, ch_eager, pg_eager) = build_and_jump_cached_with_page(st, &eager_rows, &Value::Null, &c, None, None, None, page_req);
        assert_eq!(sec_eager, sec_ref, "{label}: sections mismatch (cached eager vs uncached fresh)");
        assert_eq!(jmp_eager, jmp_ref, "{label}: jump mismatch (cached eager vs uncached fresh)");
        assert_eq!(grp_eager, grp_ref, "{label}: groups mismatch");
        assert_eq!(ch_eager, ch_ref, "{label}: chats mismatch");
        assert_eq!(pg_eager, pg_ref, "{label}: page mismatch");

        // Cached + lazy hydrate
        let (mut lazy_rows, def) = cm.hydrate_lazy(st, far);
        let (sec_lazy, jmp_lazy, grp_lazy, ch_lazy, pg_lazy) = build_and_jump_cached_with_page_lazy(
            st,
            &mut lazy_rows,
            LazySource { cm, deferred: &def },
            &Value::Null,
            &c,
            None,
            None,
            None,
            page_req,
        );
        assert_eq!(sec_lazy, sec_ref, "{label}: sections mismatch (cached lazy vs uncached fresh)");
        assert_eq!(jmp_lazy, jmp_ref, "{label}: jump mismatch (cached lazy vs uncached fresh)");
        assert_eq!(grp_lazy, grp_ref, "{label}: groups mismatch (lazy)");
        assert_eq!(ch_lazy, ch_ref, "{label}: chats mismatch (lazy)");
        assert_eq!(pg_lazy, pg_ref, "{label}: page mismatch (lazy)");
    };

    let far_list = vec![("far1".to_string(), &far_s)];
    let init_merged = merged_projects(&s, &far_list, &|_| false, &|_| String::new(), "desk", &[]);
    let cm = crate::present::merged::CachedMerged::from_merged(&init_merged, &s, &far_list);
    let p_old2_key = init_merged.iter().find(|p| p.here.as_deref() == Some("p_old2")).unwrap().key.to_string();

    let empty_open = HashSet::new();
    let all_open = HashSet::from([
        "sec:all".to_string(),
        "sec:quiet".to_string(),
        "sec:recent".to_string(),
        format!("proj-done:{p_old2_key}"),
    ]);

    // 1. Attention ON (default), collapsed & expanded, with selected, query, and page_req
    assert_full_parity(&s, &far_list, &cm, &empty_open, "", "", None, "att_on_collapsed");
    assert_full_parity(&s, &far_list, &cm, &all_open, "", "t_run", None, "att_on_expanded_sel");
    assert_full_parity(&s, &far_list, &cm, &empty_open, "Gamma", "", None, "att_on_query");
    assert_full_parity(&s, &far_list, &cm, &empty_open, "", "", Some((&p_old2_key, true)), "att_on_page");

    // 2. Single-project non-swarm churn in p_run (other 3 projects untouched!)
    assert!(s.apply(&json!({"$":"MessagePosted","thread":"t_run","role":"user","text":"next","at":NOW - 10})));
    assert_full_parity(&s, &far_list, &cm, &all_open, "", "t_run", None, "att_on_after_churn");

    // 3. Attention OFF (every_mode = true)
    assert!(s.apply(&json!({"$":"SettingSet","key":"sidebar.attention","value":"off","at":NOW - 5})));
    let init_merged2 = merged_projects(&s, &far_list, &|_| false, &|_| String::new(), "desk", &[]);
    let cm2 = crate::present::merged::CachedMerged::from_merged(&init_merged2, &s, &far_list);
    assert_full_parity(&s, &far_list, &cm2, &all_open, "", "", None, "att_off_expanded");
    assert!(s.apply(&json!({"$":"MessagePosted","thread":"t_run","role":"user","text":"again","at":NOW - 4})));
    assert_full_parity(&s, &far_list, &cm2, &all_open, "", "t_pin", None, "att_off_after_churn");

    // 4. Snoozed thread active
    assert!(s.apply(&json!({"$":"ThreadSnoozed","id":"t_ask","until":NOW + 3600,"at":NOW - 3})));
    assert_full_parity(&s, &far_list, &cm2, &empty_open, "", "", None, "snoozed_active");
    clear_proj_row_cache();
}

#[test]
fn proj_row_cache_multi_hub_no_thrash_and_parity() {
    let _guard = proj_row_cache_test_lock();
    clear_proj_row_cache();
    set_proj_row_cache_disabled(false);

    let mut s = State::new();
    s.lean = true;
    for pi in 0..12 {
        let pid = format!("p{pi:02}");
        assert!(s.apply(&pc(&pid, &format!("Proj {pi:02}"), &format!("/w/p{pi:02}"), NOW - 10_000 - pi as u64 * 100)));
        for ti in 0..20 {
            let tid = format!("t_{pi:02}_{ti:02}");
            let at = NOW - 500 - (pi as u64) * 10 - ti as u64;
            assert!(s.apply(&tc(&tid, &pid, at)));
            if ti == 0 && pi < 6 {
                assert!(s.apply(&turn(&tid, "running", at + 1)));
            } else {
                assert!(s.apply(&turn(&tid, "completed", at + 1)));
                assert!(s.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at + 2})));
            }
        }
    }
    s.rebuild_pebble_index();
    let init_merged = merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let cm = crate::present::merged::CachedMerged::from_merged(&init_merged, &s, &[]);
    let open = HashSet::from(["sec:all".to_string(), "sec:quiet".to_string()]);
    let c_data = Ctx { hub: "", now: NOW, query: "", open: &open, selected: "" };
    let c_rpc = Ctx { hub: "local", now: NOW, query: "", open: &open, selected: "t_00_00" };

    // Interleave data.sidebar.sections (hub="") and rpc.view.update (hub="local") 3 times each
    // (1st arms scope, 2nd populates, 3rd hits). Neither must evict the other.
    for _ in 0..3 {
        let (mut r1, d1) = cm.hydrate_lazy(&s, &[]);
        let (sec1, _, _, _, _) = build_and_jump_cached_with_page_lazy(&s, &mut r1, LazySource { cm: &cm, deferred: &d1 }, &Value::Null, &c_data, Some(Value::Null), Some(Value::Null), None, None);
        let (mut r2, d2) = cm.hydrate_lazy(&s, &[]);
        let (sec2, _, _, _, _) = build_and_jump_cached_with_page_lazy(&s, &mut r2, LazySource { cm: &cm, deferred: &d2 }, &Value::Null, &c_rpc, Some(Value::Null), Some(Value::Null), None, None);

        // Exact parity against uncached fresh path
        set_proj_row_cache_disabled(true);
        let fresh_rows = cm.hydrate(&s, &[]);
        let (ref1, _, _, _, _) = build_and_jump_cached_with_page(&s, &fresh_rows, &Value::Null, &c_data, Some(Value::Null), Some(Value::Null), None, None);
        let (ref2, _, _, _, _) = build_and_jump_cached_with_page(&s, &fresh_rows, &Value::Null, &c_rpc, Some(Value::Null), Some(Value::Null), None, None);
        set_proj_row_cache_disabled(false);
        assert_eq!(sec1, ref1, "hub=\"\" cached lazy output must match uncached reference");
        assert_eq!(sec2, ref2, "hub=\"local\" cached lazy output must match uncached reference");
    }

    // Both scopes for this State must be resident and populated simultaneously in proj_row_cache()
    {
        let g = proj_row_cache().lock().unwrap();
        let mine: Vec<_> = g.iter().filter(|sc| sc.key.state_id == s.state_id.0).collect();
        assert_eq!(mine.len(), 2, "both hub=\"\" and hub=\"local\" scopes must stay resident");
        assert!(mine.iter().any(|sc| sc.key.hub.is_empty() && !sc.rows.is_empty()), "hub=\"\" scope must be populated");
        assert!(mine.iter().any(|sc| sc.key.hub == "local" && !sc.rows.is_empty()), "hub=\"local\" scope must be populated");
    }

    // release_hot_proj_row_cache() clears all scopes for idle RSS
    release_hot_proj_row_cache();
    assert!(proj_row_cache().lock().unwrap().is_empty(), "release_hot_proj_row_cache must empty all scopes");
    clear_proj_row_cache();
}

#[test]
#[ignore]
fn perf_bench_hub_interleave_and_nonproj_churn() {
    let _guard = proj_row_cache_test_lock();
    clear_proj_row_cache();
    set_proj_row_cache_disabled(false);

    let mut st = State::new();
    st.lean = true;
    let now = NOW;
    for pi in 0..111usize {
        let pid = format!("p{pi:03}");
        let created = now - (pi as u64 + 1) * 86400 * 2;
        assert!(st.apply(&pc(&pid, &format!("Proj {pi:03}"), &format!("/w/org/p{pi:03}"), created)));
        let n_th = if pi == 0 { 800 } else if pi < 8 { 200 } else { 15 };
        for ti in 0..n_th {
            let tid = format!("t_{pi:03}_{ti:04}");
            let at = now.saturating_sub(if pi < 8 && ti < 3 { (ti as u64 + 1) * 60 } else { 20 * 86400 + ti as u64 * 30 });
            assert!(st.apply(&tc(&tid, &pid, at)));
            if pi == 0 && ti == 0 {
                assert!(st.apply(&turn(&tid, "running", at + 5)));
            } else {
                assert!(st.apply(&turn(&tid, "completed", at + 5)));
                assert!(st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at + 10})));
            }
        }
    }
    // Add bot + scratch + mail-run threads with project == ""
    assert!(st.apply(&json!({"$":"ThreadCreated","id":"tb_bot","project":"","title":"Bub","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":now - 100})));
    assert!(st.apply(&json!({"$":"BotSet","id":"b1","name":"Bub","thread":"tb_bot","look":0,"persona":"","at":now - 100})));
    assert!(st.apply(&json!({"$":"ThreadCreated","id":"mailcoord-b1-1","project":"","title":"Mail","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":now - 90})));
    st.rebuild_pebble_index();

    let init_merged = merged_projects(&st, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let cm = crate::present::merged::CachedMerged::from_merged(&init_merged, &st, &[]);
    let open = HashSet::from(["sec:all".to_string()]);
    let c_data = Ctx { hub: "", now, query: "", open: &open, selected: "" };
    let c_rpc = Ctx { hub: "local", now, query: "", open: &open, selected: "t_000_0000" };

    // 1. Interleaved data.sidebar.sections (hub="") + rpc.view.update (hub="local"):
    //    Old behavior: eager hydrate + single-slot ProjRowCache thrash (cleared every switch)
    let iters = 30usize;
    let t0 = std::time::Instant::now();
    for _ in 0..iters {
        clear_proj_row_cache();
        let rows_d = cm.hydrate(&st, &[]);
        let _ = build_and_jump_cached_with_page(&st, &rows_d, &Value::Null, &c_data, Some(Value::Null), Some(Value::Null), None, None);
        clear_proj_row_cache();
        let rows_r = cm.hydrate(&st, &[]);
        let _ = build_and_jump_cached_with_page(&st, &rows_r, &Value::Null, &c_rpc, Some(Value::Null), Some(Value::Null), None, None);
    }
    let old_interleave_ms = t0.elapsed().as_secs_f64() * 1000.0 / (iters as f64 * 2.0);

    //    New behavior: hydrate_lazy + multi-slot ProjRowCache (warm after 2 hits)
    clear_proj_row_cache();
    for _ in 0..2 {
        let (mut r1, d1) = cm.hydrate_lazy(&st, &[]);
        let _ = build_and_jump_cached_with_page_lazy(&st, &mut r1, LazySource { cm: &cm, deferred: &d1 }, &Value::Null, &c_data, Some(Value::Null), Some(Value::Null), None, None);
        let (mut r2, d2) = cm.hydrate_lazy(&st, &[]);
        let _ = build_and_jump_cached_with_page_lazy(&st, &mut r2, LazySource { cm: &cm, deferred: &d2 }, &Value::Null, &c_rpc, Some(Value::Null), Some(Value::Null), None, None);
    }
    let t1 = std::time::Instant::now();
    for _ in 0..iters {
        let (mut r1, d1) = cm.hydrate_lazy(&st, &[]);
        let _ = build_and_jump_cached_with_page_lazy(&st, &mut r1, LazySource { cm: &cm, deferred: &d1 }, &Value::Null, &c_data, Some(Value::Null), Some(Value::Null), None, None);
        let (mut r2, d2) = cm.hydrate_lazy(&st, &[]);
        let _ = build_and_jump_cached_with_page_lazy(&st, &mut r2, LazySource { cm: &cm, deferred: &d2 }, &Value::Null, &c_rpc, Some(Value::Null), Some(Value::Null), None, None);
    }
    let new_interleave_ms = t1.elapsed().as_secs_f64() * 1000.0 / (iters as f64 * 2.0);

    // 2. Non-project (bot/mail-run) churn:
    let g0 = st.proj_sidebar_global_rev;
    let t2 = std::time::Instant::now();
    for i in 0..iters {
        st.apply(&json!({"$":"MessagePosted","thread":"tb_bot","msg":format!("bm{i}"),"role":"user","text":"ping","at":now - 50 + i as u64}));
        st.apply(&json!({"$":"MessagePosted","thread":"mailcoord-b1-1","msg":format!("mm{i}"),"role":"assistant","text":"done","at":now - 50 + i as u64}));
        let (mut r2, d2) = cm.hydrate_lazy(&st, &[]);
        let _ = build_and_jump_cached_with_page_lazy(&st, &mut r2, LazySource { cm: &cm, deferred: &d2 }, &Value::Null, &c_rpc, Some(Value::Null), Some(Value::Null), None, None);
    }
    let new_churn_ms = t2.elapsed().as_secs_f64() * 1000.0 / iters as f64;
    assert_eq!(st.proj_sidebar_global_rev, g0, "bot/mail-run churn must not bump proj_sidebar_global_rev");

    eprintln!(
        "BENCH sections interleave: old={old_interleave_ms:.3}ms/call new={new_interleave_ms:.3}ms/call ({:.1}x) | non-proj churn: new={new_churn_ms:.3}ms/call (vs old global-wipe ~{old_interleave_ms:.3}ms/call, {:.1}x)",
        old_interleave_ms / new_interleave_ms.max(0.001),
        old_interleave_ms / new_churn_ms.max(0.001),
    );
    clear_proj_row_cache();
}

#[test]
#[ignore]
fn perf_bench_sections_hydrate_14k() {
    let _guard = proj_row_cache_test_lock();
    clear_proj_row_cache();

    let mut st = State::new();
    st.lean = true;
    let n_projs = 111usize;
    let now = NOW;
    for pi in 0..n_projs {
        let pid = format!("p{pi:03}");
        let created = now - (pi as u64 + 1) * 86400 * 2;
        assert!(st.apply(&pc(&pid, &format!("Proj {pi:03}"), &format!("/w/org/p{pi:03}"), created)));
        // Realistic distribution: p000 has 3,000 threads, p001..p007 have 500 each, rest have ~80 each (~14,500 total)
        let n_th = if pi == 0 { 3000 } else if pi < 8 { 500 } else { 78 };
        for ti in 0..n_th {
            let tid = format!("t_{pi:03}_{ti:04}");
            let age = if pi == 0 && ti < 5 {
                (ti as u64 + 1) * 60
            } else if pi < 8 && ti < 2 {
                (ti as u64 + 1) * 3600
            } else {
                20 * 86400 + (pi as u64) * 3600 + (ti as u64) * 30
            };
            let at = now.saturating_sub(age);
            assert!(st.apply(&tc(&tid, &pid, at)));
            if pi == 0 && ti == 0 {
                assert!(st.apply(&turn(&tid, "running", at + 5)));
            } else if pi == 0 && ti == 1 {
                assert!(st.apply(&json!({"$":"PendingChanged","thread":tid,"count":1,"at":at + 5})));
            } else {
                assert!(st.apply(&turn(&tid, "completed", at + 5)));
                assert!(st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at + 10})));
            }
        }
    }
    st.rebuild_pebble_index();
    let total_threads = st.threads.len();
    let init_merged = merged_projects(&st, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let cm = crate::present::merged::CachedMerged::from_merged(&init_merged, &st, &[]);
    let open = HashSet::new();
    let c = Ctx { hub: "h", now, query: "", open: &open, selected: "t_000_0000" };

    // Mutate 1 thread in p000 (single-project non-swarm churn)
    assert!(st.apply(&json!({"$":"MessagePosted","thread":"t_000_0000","role":"user","text":"bump","at":now - 5})));

    let iters = 20u32;

    // BEFORE: eager hydrate + ProjRow/ProjFacts caches disabled
    set_proj_row_cache_disabled(true);
    let t0 = std::time::Instant::now();
    for _ in 0..iters {
        let rows = std::hint::black_box(cm.hydrate(&st, &[]));
        std::hint::black_box(rows);
    }
    let before_hydrate_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let eager_rows = cm.hydrate(&st, &[]);
    let t1 = std::time::Instant::now();
    for _ in 0..iters {
        let res = build_and_jump_cached_with_page(&st, &eager_rows, &Value::Null, &c, Some(Value::Null), Some(Value::Null), Some(Value::Null), None);
        std::hint::black_box(res);
    }
    let before_sections_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let t2 = std::time::Instant::now();
    for _ in 0..iters {
        let res = build_and_jump_cached_with_page(&st, &eager_rows, &Value::Null, &c, None, Some(Value::Null), Some(Value::Null), None);
        std::hint::black_box(res);
    }
    let before_sec_jump_ms = t2.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    // AFTER: lazy hydrate + warm ProjFactsCache + ProjRowCache under single-project churn
    set_proj_row_cache_disabled(false);
    clear_proj_row_cache();
    // 2 warm-up passes (arms ProjRowCache 2-hit scope + populates ProjFactsCache & ProjRowCache)
    for _ in 0..2 {
        let (mut r, d) = cm.hydrate_lazy(&st, &[]);
        let _ = build_and_jump_cached_with_page_lazy(&st, &mut r, LazySource { cm: &cm, deferred: &d }, &Value::Null, &c, None, Some(Value::Null), Some(Value::Null), None);
    }

    let t3 = std::time::Instant::now();
    for _ in 0..iters {
        let (r, d) = cm.hydrate_lazy(&st, &[]);
        std::hint::black_box((r, d));
    }
    let after_hydrate_lazy_ms = t3.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let t4 = std::time::Instant::now();
    for i in 0..iters {
        assert!(st.apply(&json!({"$":"MessagePosted","thread":"t_000_0000","role":"user","text":"tick","at":now - 4 + i as u64})));
        let (mut r, d) = cm.hydrate_lazy(&st, &[]);
        let res = build_and_jump_cached_with_page_lazy(&st, &mut r, LazySource { cm: &cm, deferred: &d }, &Value::Null, &c, Some(Value::Null), Some(Value::Null), Some(Value::Null), None);
        std::hint::black_box(res);
    }
    let after_hydrate_plus_sections_ms = t4.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let t5 = std::time::Instant::now();
    for i in 0..iters {
        assert!(st.apply(&json!({"$":"MessagePosted","thread":"t_000_0000","role":"user","text":"tick2","at":now + 20 + i as u64})));
        let (mut r, d) = cm.hydrate_lazy(&st, &[]);
        let res = build_and_jump_cached_with_page_lazy(&st, &mut r, LazySource { cm: &cm, deferred: &d }, &Value::Null, &c, None, Some(Value::Null), Some(Value::Null), None);
        std::hint::black_box(res);
    }
    let after_hydrate_plus_sec_jump_ms = t5.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    eprintln!(
        "BENCH_SECTIONS_14K projects={n_projs} threads={total_threads}\n\
         BEFORE hydrate_eager={before_hydrate_ms:.3}ms sections_only={before_sections_ms:.3}ms sections+jump={before_sec_jump_ms:.3}ms total_no_jump={:.3}ms total_with_jump={:.3}ms\n\
         AFTER  hydrate_lazy={after_hydrate_lazy_ms:.3}ms hydrate+sections={after_hydrate_plus_sections_ms:.3}ms hydrate+sections+jump={after_hydrate_plus_sec_jump_ms:.3}ms",
        before_hydrate_ms + before_sections_ms,
        before_hydrate_ms + before_sec_jump_ms,
    );
    clear_proj_row_cache();
}

#[test]
fn proj_facts_and_row_cache_parity_with_selected_and_live_swarm() {
    let _guard = proj_row_cache_test_lock();
    let now = 1_800_000_000u64;
    let mut st = State::new();
    // Create 6 projects; p000 has 40 threads + 1 live swarm (3 members) + 1 subthread.
    for pi in 0..6usize {
        let pid = format!("p{pi:03}");
        assert!(st.apply(&pc(&pid, &format!("Proj {pi}"), &format!("/p/{pi}"), now - 100_000 + pi as u64)));
        let n_th = if pi == 0 { 40 } else { 8 };
        for ti in 0..n_th {
            let tid = format!("t_{pi:03}_{ti:03}");
            let at = now - 5_000 - (ti as u64) * 60;
            assert!(st.apply(&tc(&tid, &pid, at)));
            if pi == 0 && ti == 0 {
                assert!(st.apply(&json!({"$":"ThreadPinned","id":tid,"pinned":true,"at":at + 1})));
                assert!(st.apply(&turn(&tid, "completed", at + 2)));
            } else if pi == 0 && ti == 1 {
                assert!(st.apply(&turn(&tid, "running", at + 2)));
            } else if pi == 0 && ti == 2 {
                assert!(st.apply(&json!({"$":"PendingChanged","thread":tid,"count":1,"at":at + 2})));
            } else if pi == 0 && ti == 3 {
                // Subthread of t_000_000
                assert!(st.apply(&json!({"$":"ThreadParentSet","id":tid,"parent":"t_000_000","at":at + 2})));
                assert!(st.apply(&turn(&tid, "completed", at + 3)));
                assert!(st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at + 4})));
            } else if pi == 0 && (10..13).contains(&ti) {
                assert!(st.apply(&turn(&tid, "idle", at + 2)));
            } else {
                assert!(st.apply(&turn(&tid, "completed", at + 2)));
                assert!(st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at + 4})));
            }
        }
    }
    // Live swarm in p000 with members t_000_010..012
    assert!(st.apply(&json!({
        "$":"RoomSet","id":"sw1","name":"Swarm 1","kind":"swarm","project":"p000","state":"active",
        "members":"thread:t_000_010\nthread:t_000_011\nthread:t_000_012","at":now - 200
    })));
    st.rebuild_pebble_index();

    let init_merged = merged_projects(&st, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let cm = crate::present::merged::CachedMerged::from_merged(&init_merged, &st, &[]);
    let open = HashSet::new();

    let verify_parity = |st: &State, cm: &crate::present::merged::CachedMerged, sel: &str, label: &str| {
        let c = Ctx { hub: "h", now, query: "", open: &open, selected: sel };
        // Warm cached lazy path (2 passes to arm ProjRowCache + hit ProjFactsCache)
        set_proj_row_cache_disabled(false);
        let (mut r1, d1) = cm.hydrate_lazy(st, &[]);
        let _ = build_and_jump_cached_with_page_lazy(st, &mut r1, LazySource { cm, deferred: &d1 }, &Value::Null, &c, None, None, None, None);
        let (mut r2, d2) = cm.hydrate_lazy(st, &[]);
        let (sec_cached, jump_cached, grp_cached, _, _) = build_and_jump_cached_with_page_lazy(st, &mut r2, LazySource { cm, deferred: &d2 }, &Value::Null, &c, None, None, None, None);

        // Reference uncached eager path
        set_proj_row_cache_disabled(true);
        let eager = cm.hydrate(st, &[]);
        let (sec_ref, jump_ref, grp_ref, _, _) = build_and_jump_cached_with_page(st, &eager, &Value::Null, &c, None, None, None, None);
        set_proj_row_cache_disabled(false);

        assert_eq!(sec_cached, sec_ref, "sections parity failed ({label})");
        assert_eq!(jump_cached, jump_ref, "jump parity failed ({label})");
        assert_eq!(grp_cached, grp_ref, "groupsTo parity failed ({label})");
    };

    // 1. Attention-only mode: selected is a plain thread inside p000
    clear_proj_row_cache();
    verify_parity(&st, &cm, "t_000_005", "attention-plain-sel");

    // 2. Switch selected to a subthread inside p000 (exercises nest_on_show on deferred project)
    verify_parity(&st, &cm, "t_000_003", "attention-subthread-sel");

    // 3. Live swarm churn (TurnChanged + MessagePosted on live swarm member; non_swarm_sidebar_rev unchanged!)
    let nsr0 = st.non_swarm_sidebar_rev;
    let pr0 = st.proj_sidebar_rev("p000");
    assert!(st.apply(&turn("t_000_010", "running", now - 20)));
    assert!(st.apply(&json!({"$":"MessagePosted","thread":"t_000_010","role":"assistant","text":"working","at":now - 10})));
    assert_eq!(st.non_swarm_sidebar_rev, nsr0);
    assert_eq!(st.proj_sidebar_rev("p000"), pr0);
    verify_parity(&st, &cm, "t_000_005", "attention-after-swarm-running");

    // 4. Swarm member finishes turn
    assert!(st.apply(&turn("t_000_010", "completed", now - 5)));
    assert_eq!(st.non_swarm_sidebar_rev, nsr0);
    verify_parity(&st, &cm, "t_000_005", "attention-after-swarm-completed");

    // 5. Switch to `sidebar.attention = off` (every mode) and test parity with selected thread + swarm churn
    assert!(st.apply(&json!({"$":"SettingSet","key":ATTENTION,"value":"off","at":now - 2})));
    let cm2 = crate::present::merged::CachedMerged::from_merged(
        &merged_projects(&st, &[], &|_| false, &|_| String::new(), "desk", &[]),
        &st,
        &[],
    );
    clear_proj_row_cache();
    verify_parity(&st, &cm2, "t_000_001", "every-mode-active-sel");
    verify_parity(&st, &cm2, "t_000_005", "every-mode-done-sel");
    assert!(st.apply(&turn("t_000_011", "running", now - 1)));
    verify_parity(&st, &cm2, "t_000_001", "every-mode-after-swarm-churn");
    clear_proj_row_cache();
}

/// Three projects: one with a thread that needs the person, one that runs, one that is quiet.
fn three_projects(every: bool) -> State {
    let mut evs = vec![
        pc("p1", "Alpha", "/w/acme/alpha", NOW - 5000), pc("p2", "Beta", "/w/acme/beta", NOW - 6000), pc("p3", "Gamma", "/w/acme/gamma", NOW - 40 * DAY),
        tc("t1", "p1", NOW - 400), json!({"$":"PendingChanged","thread":"t1","count":1,"at":NOW - 350}),
        tc("t1b", "p1", NOW - 900), turn("t1b", "completed", NOW - 800),
        tc("t2", "p2", NOW - 300), turn("t2", "running", NOW - 200),
        tc("t3", "p3", NOW - 35 * DAY), turn("t3", "completed", NOW - 35 * DAY),
    ];
    if every { evs.push(set(ATTENTION, "off", NOW - 10)); }
    let mut s = st(&evs);
    s.rebuild_pebble_index();
    s
}

/// The sections and the jump list from lazily hydrated rows with the caches on, and from full rows without a cache.
fn lazy_and_plain(s: &State, far: &[(String, &State)], cm: &crate::present::merged::CachedMerged, open: &HashSet<String>) -> ((Value, Value), (Value, Value)) {
    let c = Ctx { hub: "h", now: NOW, query: "", open, selected: "" };
    let (mut rows, deferred) = cm.hydrate_lazy(s, far);
    let (sec, jump, _, _, _) = build_and_jump_cached_with_page_lazy(s, &mut rows, LazySource { cm, deferred: &deferred }, &Value::Null, &c, None, None, None, None);
    set_proj_row_cache_disabled(true);
    let full = cm.hydrate(s, far);
    let (sec0, jump0, _, _, _) = build_and_jump_cached_with_page(s, &full, &Value::Null, &c, None, None, None, None);
    set_proj_row_cache_disabled(false);
    ((sec, jump), (sec0, jump0))
}

/// Whatever another build does to the facts cache after this one looked into it, no project is drawn without its threads.
#[test]
fn a_facts_cache_changed_after_the_look_never_empties_a_project() {
    let _guard = proj_row_cache_test_lock();
    set_proj_row_cache_disabled(false);
    fn another_key() {
        let key = ProjFactsScopeKey { st_ptr: 1, state_id: u64::MAX, proj_sidebar_global_rev: 0, every: false };
        let mut g = proj_facts_cache().lock().unwrap();
        g.clear();
        g.push(ProjFactsCacheScope { key, rows: Default::default() });
    }
    fn full_and_cleared() { for sc in proj_facts_cache().lock().unwrap().iter_mut() { sc.rows.clear() } }
    fn gone() { proj_facts_cache().lock().unwrap().clear() }
    struct Unhook;
    impl Drop for Unhook { fn drop(&mut self) { AFTER_FACTS_LOOK.with(|h| h.set(None)) } }
    let _unhook = Unhook;
    let open = HashSet::from(["sec:all".to_string(), "sec:quiet".to_string()]);
    let mut wrong = vec![];
    for every in [false, true] {
        let s = three_projects(every);
        let cm = crate::present::merged::CachedMerged::from_merged(&merged_projects(&s, &[], &|_| false, &|_| String::new(), "desk", &[]), &s, &[]);
        for (what, f) in [("another key", another_key as fn()), ("cleared", full_and_cleared), ("gone", gone)] {
            clear_proj_row_cache();
            AFTER_FACTS_LOOK.with(|h| h.set(None));
            let (warm, plain) = lazy_and_plain(&s, &[], &cm, &open);
            assert_eq!(warm, plain, "first build, every={every}");
            // only the facts are left, so that every row is drawn anew
            proj_row_cache().lock().unwrap().clear();
            AFTER_FACTS_LOOK.with(|h| h.set(Some(f)));
            let (got, plain) = lazy_and_plain(&s, &[], &cm, &open);
            if got != plain { wrong.push(format!("{what}, every={every}")); }
            // and nothing wrong was kept for the next one
            AFTER_FACTS_LOOK.with(|h| h.set(None));
            for n in 1..3 {
                let (got, plain) = lazy_and_plain(&s, &[], &cm, &open);
                if got != plain { wrong.push(format!("{what}, every={every}, build {n} after it")); }
            }
        }
    }
    clear_proj_row_cache();
    assert!(wrong.is_empty(), "drawn unlike the plain build: {wrong:#?}");
}

/// A machine is linked that has one of the projects too, without a thread in it: the project keeps this machine's threads.
#[test]
fn a_project_that_a_linked_machine_has_too_keeps_its_threads() {
    let _guard = proj_row_cache_test_lock();
    set_proj_row_cache_disabled(false);
    let open = HashSet::from(["sec:all".to_string(), "sec:quiet".to_string()]);
    let mut wrong = vec![];
    for every in [false, true] {
        let s = three_projects(every);
        let lap = st(&[pc("L~q1", "Alpha", "/home/x/alpha", NOW - 9000)]);
        let far = vec![("laptop".to_string(), &lap)];
        let origin = |r: &str| if r == "/w/acme/alpha" { "example.org/acme/alpha".to_string() } else { String::new() };
        let merged = |far: &[(String, &State)]| crate::present::merged::CachedMerged::from_merged(
            &crate::present::merged::merged_projects_in(&s, far, &|_| false, &|_| "example.org/acme/alpha".to_string(), &|_| String::new(), "desk", &[], &origin, &|_| String::new()), &s, far);
        clear_proj_row_cache();
        let alone = merged(&[]);
        for _ in 0..2 { let (got, plain) = lazy_and_plain(&s, &[], &alone, &open); assert_eq!(got, plain, "before the link, every={every}"); }
        let linked = merged(&far);
        let (rows, deferred) = linked.hydrate_lazy(&s, &far);
        let i = rows.iter().position(|p| p.here.as_deref() == Some("p1")).unwrap();
        assert_eq!((rows[i].ids.len(), deferred[i].is_some()), (2, true), "one row for both copies, its threads left for later");
        for n in 1..4 {
            let (got, plain) = lazy_and_plain(&s, &far, &linked, &open);
            if got != plain { wrong.push(format!("every={every}, build {n} after the link")); }
        }
    }
    clear_proj_row_cache();
    assert!(wrong.is_empty(), "drawn unlike the plain build: {wrong:#?}");
}

#[test]
#[ignore]
fn bench_selected_2453_and_swarm_churn() {
    let _guard = proj_row_cache_test_lock();
    let now = 1_800_000_000u64;
    let mut st = State::new();
    let n_projs = 111usize;
    for pi in 0..n_projs {
        let pid = format!("p{pi:03}");
        assert!(st.apply(&pc(&pid, &format!("Project {pi:03}"), &format!("/p/{pi:03}"), now - 500_000 + pi as u64)));
        let n_th = if pi == 0 { 2453 } else if pi < 10 { 60 } else { 15 };
        for ti in 0..n_th {
            let tid = format!("t_{pi:03}_{ti:04}");
            let at = now - 300_000 + (ti as u64) * 5;
            assert!(st.apply(&tc(&tid, &pid, at)));
            if pi == 0 && ti == 0 {
                assert!(st.apply(&turn(&tid, "running", at + 2)));
            } else if pi == 0 && ti == 1 {
                assert!(st.apply(&json!({"$":"PendingChanged","thread":tid,"count":1,"at":at + 2})));
            } else if pi == 0 && (2..10).contains(&ti) {
                assert!(st.apply(&turn(&tid, "idle", at + 2)));
            } else {
                assert!(st.apply(&turn(&tid, "completed", at + 2)));
                assert!(st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at + 4})));
            }
        }
    }
    let members: Vec<String> = (2..10).map(|i| format!("thread:t_000_{i:04}")).collect();
    assert!(st.apply(&json!({
        "$":"RoomSet","id":"sw_live","name":"Live Swarm","kind":"swarm","project":"p000","state":"active",
        "members":members.join("\n"),"at":now - 100
    })));
    st.rebuild_pebble_index();
    let init_merged = merged_projects(&st, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let cm = crate::present::merged::CachedMerged::from_merged(&init_merged, &st, &[]);
    let open = HashSet::new();
    // Selected thread is inside the 2,453-thread project `p000` (Helmut's live Backplane case!)
    let c = Ctx { hub: "h", now, query: "", open: &open, selected: "t_000_0020" };

    let iters = 30u32;

    // BEFORE: eager hydrate + uncached sections (what happened before because check_sel & has_live_swarm_member bypassed caches)
    set_proj_row_cache_disabled(true);
    let t0 = std::time::Instant::now();
    for i in 0..iters {
        let turn_s = if i % 2 == 0 { "running" } else { "completed" };
        assert!(st.apply(&turn("t_000_0002", turn_s, now - 50 + i as u64)));
        let rows = cm.hydrate(&st, &[]);
        let res = build_and_jump_cached_with_page(&st, &rows, &Value::Null, &c, Some(Value::Null), Some(Value::Null), Some(Value::Null), None);
        std::hint::black_box(res);
    }
    let before_no_jump_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let t1 = std::time::Instant::now();
    for i in 0..iters {
        let turn_s = if i % 2 == 0 { "running" } else { "completed" };
        assert!(st.apply(&turn("t_000_0002", turn_s, now - 20 + i as u64)));
        let rows = cm.hydrate(&st, &[]);
        let res = build_and_jump_cached_with_page(&st, &rows, &Value::Null, &c, None, Some(Value::Null), Some(Value::Null), None);
        std::hint::black_box(res);
    }
    let before_with_jump_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    // AFTER: lazy hydrate + warm ProjFactsCache + ProjRowCache (even with c.selected inside p000 + live swarm!)
    set_proj_row_cache_disabled(false);
    clear_proj_row_cache();
    for _ in 0..2 {
        let (mut r, d) = cm.hydrate_lazy(&st, &[]);
        let _ = build_and_jump_cached_with_page_lazy(&st, &mut r, LazySource { cm: &cm, deferred: &d }, &Value::Null, &c, None, Some(Value::Null), Some(Value::Null), None);
    }

    let t2 = std::time::Instant::now();
    for i in 0..iters {
        let turn_s = if i % 2 == 0 { "running" } else { "completed" };
        assert!(st.apply(&turn("t_000_0002", turn_s, now + 20 + i as u64)));
        let (mut r, d) = cm.hydrate_lazy(&st, &[]);
        let res = build_and_jump_cached_with_page_lazy(&st, &mut r, LazySource { cm: &cm, deferred: &d }, &Value::Null, &c, Some(Value::Null), Some(Value::Null), Some(Value::Null), None);
        std::hint::black_box(res);
    }
    let after_no_jump_ms = t2.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let t3 = std::time::Instant::now();
    for i in 0..iters {
        let turn_s = if i % 2 == 0 { "running" } else { "completed" };
        assert!(st.apply(&turn("t_000_0002", turn_s, now + 60 + i as u64)));
        let (mut r, d) = cm.hydrate_lazy(&st, &[]);
        let res = build_and_jump_cached_with_page_lazy(&st, &mut r, LazySource { cm: &cm, deferred: &d }, &Value::Null, &c, None, Some(Value::Null), Some(Value::Null), None);
        std::hint::black_box(res);
    }
    let after_with_jump_ms = t3.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    eprintln!(
        "BENCH_SELECTED_2453_SWARM projects={n_projs} p000_threads=2453 total_threads={}\n\
         BEFORE (eager+uncached)  sections_only={before_no_jump_ms:.3}ms  sections+jump={before_with_jump_ms:.3}ms\n\
         AFTER  (lazy+cached)     sections_only={after_no_jump_ms:.3}ms  sections+jump={after_with_jump_ms:.3}ms",
        st.threads.len(),
    );
    clear_proj_row_cache();
}

#[test]
fn deferred_facts_jump_and_recent_parity_unsorted_and_open_recent() {
    let _guard = proj_row_cache_test_lock();
    clear_proj_row_cache();
    let now = 1_800_000_000u64;
    let mut st = State::default();
    for pi in 0..8usize {
        let pid = format!("p{pi:02}");
        assert!(st.apply(&pc(&pid, &format!("Proj {pi}"), &format!("/tmp/p{pi:02}"), 100 + pi as u64)));
        for ti in 0..40usize {
            let tid = format!("t_{pi:02}_{ti:03}");
            // Deliberately non-monotonic activities so `threads_desc` is tested for both sorted & unsorted orders.
            let age = if ti % 5 == 0 {
                (ti as u64) * 300 + (pi as u64) * 7 // within RECENT (2 days)
            } else if ti % 5 == 1 {
                3 * 86_400 + (ti as u64) * 100 + (pi as u64) * 7 // between RECENT and UNREAD_KEEP (14 days)
            } else {
                20 * 86_400 + (ti as u64) * 600 + (pi as u64) * 7 // older than UNREAD_KEEP
            };
            let at = now - age;
            assert!(st.apply(&tc(&tid, &pid, at)));
            assert!(st.apply(&turn(&tid, "completed", at)));
            if ti % 5 == 1 && pi < 3 {
                // Unread result between 2d and 14d old
                assert!(st.apply(&json!({"$":"SettingSet","key":format!("autosettle.output.{tid}"),"value":"out-1","at":at})));
            }
            if ti == 3 && pi == 0 {
                // Needs-you special thread
                assert!(st.apply(&json!({"$":"PendingChanged","thread":tid,"n":1,"at":now - 10})));
            }
            if ti == 4 && pi == 1 {
                // Archived thread (must be excluded from recent & jump)
                assert!(st.apply(&json!({"$":"ThreadArchived","id":tid,"archived":true,"at":at})));
            }
        }
    }
    // Add a live swarm with 2 members inside p00
    assert!(st.apply(&json!({
        "$":"RoomSet","id":"sw_live","name":"Live Swarm","kind":"swarm","project":"p00",
        "state":"active","members":"thread:t_00_005\nthread:t_00_006","at":now - 5
    })));
    assert!(st.apply(&turn("t_00_005", "running", now - 2)));
    st.rebuild_pebble_index();
    let init_merged = merged_projects(&st, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let cm = crate::present::merged::CachedMerged::from_merged(&init_merged, &st, &[]);

    for open_recent in [false, true] {
        let mut open = HashSet::new();
        if open_recent {
            open.insert("sec:recent".to_string());
        }
        let c = Ctx { hub: "local", now, query: "", open: &open, selected: "t_00_001" };

        // Reference: caches disabled + eager hydrate
        set_proj_row_cache_disabled(true);
        let rows_ref = cm.hydrate(&st, &[]);
        let (sec_ref, jump_ref, groups_ref, _, _) =
            build_and_jump_cached_with_page(&st, &rows_ref, &Value::Null, &c, None, None, None, None);

        // Cached: warm ProjFactsCache then hit deferred path on lazy hydrate
        set_proj_row_cache_disabled(false);
        clear_proj_row_cache();
        for pass in 0..3 {
            let (mut rows_lazy, def) = cm.hydrate_lazy(&st, &[]);
            let (sec_got, jump_got, groups_got, _, _) = build_and_jump_cached_with_page_lazy(
                &st,
                &mut rows_lazy,
                LazySource { cm: &cm, deferred: &def },
                &Value::Null,
                &c,
                None,
                None,
                None,
                None,
            );
            assert_eq!(sec_got, sec_ref, "sections mismatch (open_recent={open_recent}, pass={pass})");
            assert_eq!(jump_got, jump_ref, "jump mismatch (open_recent={open_recent}, pass={pass})");
            assert_eq!(groups_got, groups_ref, "groups mismatch (open_recent={open_recent}, pass={pass})");
        }
    }
    clear_proj_row_cache();
}

#[test]
fn sections_15k_scale_proj_facts_cache_parity_and_bench() {
    use std::time::Instant;
    let _guard = proj_row_cache_test_lock();
    let now = 2_000_000_000u64;
    let mut st = State::new();
    st.lean = true;
    // 110 projects, 15,000 threads (p000 has 6,000 threads like Backplane; remaining 9,000 across p001..p109)
    for pi in 0..110usize {
        let pid = format!("p{pi:03}");
        st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {pi}"),"root":format!("/home/user/proj-{pi}"),"at":now - 10_000_000}));
    }
    for ti in 0..15_000usize {
        let pid = if ti < 6_000 { "p000".to_string() } else { format!("p{:03}", 1 + (ti % 109)) };
        let tid = format!("t{ti:05}");
        // Spread activity across 180 days so most threads are older than RECENT (2d), like live production.
        let act = now - ((ti as u64) * 1000);
        st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread title {ti}"),"at":act}));
        if ti % 100 == 0 && ti < 500 {
            st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":now - 30}));
        } else {
            st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":act}));
        }
    }
    // 200,000 settings in `st.settings` (realistic live scale)
    for si in 0..200_000usize {
        st.settings.insert(format!("told.k{}-{si}-0", now - (si as u64 % 86_400)), "1".to_string());
    }
    st.apply(&json!({"$":"RoomSet","id":"r_gen","name":"general","at":now - 100}));

    let open: HashSet<String> = HashSet::new();
    let c = Ctx { hub: "local", now, query: "", open: &open, selected: "t00000" };
    let merged = merged_projects(&st, &[], &|_| false, &|_| String::new(), "desk", &[]);
    let cm = crate::present::merged::CachedMerged::from_merged(&merged, &st, &[]);

    // 1. Reference (caches disabled)
    set_proj_row_cache_disabled(true);
    let t_ref = Instant::now();
    let rows_ref = cm.hydrate(&st, &[]);
    let (sec_ref, jump_ref, groups_ref, _, _) =
        build_and_jump_cached_with_page(&st, &rows_ref, &Value::Null, &c, None, None, None, None);
    let ref_ms = t_ref.elapsed().as_secs_f64() * 1000.0;

    // 2. Cold ProjFactsCache build (allocates borrowed r3_jump_raw + time-filtered recent cands)
    set_proj_row_cache_disabled(false);
    clear_proj_row_cache();
    let t_cold = Instant::now();
    let (mut rows_cold, def_cold) = cm.hydrate_lazy(&st, &[]);
    let (sec_cold, jump_cold, groups_cold, _, _) = build_and_jump_cached_with_page_lazy(
        &st, &mut rows_cold, LazySource { cm: &cm, deferred: &def_cold }, &Value::Null, &c, None, None, None, None,
    );
    let cold_ms = t_cold.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(sec_cold, sec_ref, "cold sections parity mismatch");
    assert_eq!(jump_cold, jump_ref, "cold jump parity mismatch");
    assert_eq!(groups_cold, groups_ref, "cold groups parity mismatch");

    // 3. After `alert.*` and non-swarm `RoomPosted`: `proj_sidebar_global_rev` stays warm -> 100% ProjFactsCache hit!
    let g_before = st.proj_sidebar_global_rev;
    st.apply(&json!({"$":"SettingSet","key":"alert.t00000","value":"done\tturn-t00000\tm1\t10.1\t","at":now}));
    st.apply(&json!({"$":"RoomPosted","room":"r_gen","msg":"rm1","from":"bot","text":"hi","at":now}));
    assert_eq!(st.proj_sidebar_global_rev, g_before, "alert.* + non-swarm RoomPosted must not wipe ProjFactsCache");

    let t_warm = Instant::now();
    let (mut rows_warm, def_warm) = cm.hydrate_lazy(&st, &[]);
    let (sec_warm, jump_warm, groups_warm, _, _) = build_and_jump_cached_with_page_lazy(
        &st, &mut rows_warm, LazySource { cm: &cm, deferred: &def_warm }, &Value::Null, &c, None, None, None, None,
    );
    let warm_ms = t_warm.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(sec_warm, sec_ref, "warm sections parity mismatch");
    assert_eq!(jump_warm, jump_ref, "warm jump parity mismatch");
    assert_eq!(groups_warm, groups_ref, "warm groups parity mismatch");

    // 4. Single-project miss (p001 touched via `launch.t06000`): p000 (6k threads) + 108 others stay cached!
    st.apply(&json!({"$":"SettingSet","key":"launch.t06000","value":"1bot","at":now}));
    assert_eq!(st.proj_sidebar_global_rev, g_before, "launch.<tid> must not wipe ProjFactsCache");
    let t_one = Instant::now();
    let (mut rows_one, def_one) = cm.hydrate_lazy(&st, &[]);
    let _ = build_and_jump_cached_with_page_lazy(
        &st, &mut rows_one, LazySource { cm: &cm, deferred: &def_one }, &Value::Null, &c, None, None, None, None,
    );
    let one_ms = t_one.elapsed().as_secs_f64() * 1000.0;

    eprintln!(
        "[bench present.sections 15k threads / 110 projects / 200k settings] \
         uncached={ref_ms:.2}ms | cold_build={cold_ms:.2}ms | warm_after_alert_room={warm_ms:.2}ms ({:.1}x) | single_proj_miss={one_ms:.2}ms ({:.1}x)",
        ref_ms / warm_ms.max(0.01),
        ref_ms / one_ms.max(0.01),
    );
    clear_proj_row_cache();
}

#[test]
fn h47_query_after_an_older_match_gets_a_turn() { query_after_turn(2, false); }

#[test]
fn h47_query_after_an_older_match_gets_a_turn_beyond_limit() { query_after_turn(UNDER + 1, false); }

#[test]
fn query_after_a_live_swarm_member_gets_a_turn() { query_after_turn(UNDER + 1, true); }

fn query_after_turn(n: usize, swarm: bool) {
    let _guard = proj_row_cache_test_lock();
    let open = HashSet::new();
    let reg = std::sync::Arc::new(Vec::new());
    let mirrors = crate::mirror::Mirrors::default();
    mirrors.set_here("desk");
    clear_proj_row_cache();
    let mut s = st(&[pc("p", "Demo", "/nowhere/p", NOW - 100)]);
    for i in 0..n {
        assert!(s.apply(&tc(&format!("t{i}"), "p", NOW - 90 + i as u64)));
    }
    if swarm {
        assert!(s.apply(&json!({"$":"RoomSet","id":"r","name":"Live","kind":"swarm",
            "project":"p","state":"active","members":"thread:t0","at":NOW - 1})));
    }
    let check = |s: &State, now| {
        let c = Ctx { now, query: "T", ..ctx(&open) };
        let (_, cm, _) = crate::present::screen::shared_join_and_merged(s, &[], &mirrors, &reg);
        let (mut rows, deferred) = cm.hydrate_lazy_all(s, &[]);
        let cached = build_and_jump_cached_with_page_lazy(
            s, &mut rows, LazySource { cm: &cm, deferred: &deferred },
            &Value::Null, &c, None, None, None, None,
        );
        set_proj_row_cache_disabled(true);
        let full = build_and_jump_cached_with_page(s, &rows_of(s), &Value::Null, &c, None, None, None, None);
        set_proj_row_cache_disabled(false);
        assert_eq!(cached, full, "{n} matches at {now}");
    };
    check(&s, NOW);
    let rev = s.proj_sidebar_rev("p");
    // t0 was last, outside the visible eight in the larger case.
    assert!(s.apply(&turn("t0", "running", NOW + 1)));
    assert_eq!(s.proj_sidebar_rev("p") == rev, swarm);
    check(&s, NOW + 1);
    // A second change with equal activity must respect the ID tie-break.
    assert!(s.apply(&turn("t1", "running", NOW + 1)));
    check(&s, NOW + 1);
}

#[test]
fn search_keeps_remote_matches_when_another_project_is_snoozed() {
    let _guard = proj_row_cache_test_lock();
    set_proj_row_cache_disabled(false);
    clear_proj_row_cache();
    let s = st(&[
        pc("p", "Alpha", "/nowhere/p", NOW - 90), set("project.link.p", "pair", NOW - 80),
        pc("q", "Beta", "/nowhere/q", NOW - 70), tc("c", "q", NOW - 60),
        json!({"$":"ThreadSnoozed","id":"c","until":NOW+60,"at":NOW-1}),
    ]);
    let peer = st(&[
        pc("L1~fp", "Alpha", "/nowhere/fp", NOW - 50), set("project.link.fp", "pair", NOW - 40),
        tc("L1~z", "L1~fp", NOW - 30),
    ]);
    let far = [("win".to_string(), &peer)];
    let full = merged_projects(&s, &far, &|_| false, &|_| String::new(), "desk", &[]);
    let cm = crate::present::merged::CachedMerged::from_merged(&full, &s, &far);
    let open = HashSet::new();
    let c = Ctx { query: "T", ..ctx(&open) };
    let draw = || {
        let (mut rows, deferred) = cm.hydrate_lazy_all(&s, &far);
        build_and_jump_cached_with_page_lazy_far(
            &s, &far, &mut rows, LazySource { cm: &cm, deferred: &deferred },
            &Value::Null, &c, None, None, None, None,
        )
    };
    let cold = draw();
    assert!(cold.0.as_array().unwrap().iter()
        .flat_map(|section| section["rows"].as_array().into_iter().flatten())
        .flat_map(|row| row["threads"].as_array().into_iter().flatten())
        .any(|thread| thread["id"] == "h|L1~z"));
    assert_eq!(draw(), cold);
}

#[test]
fn paired_project_lazy_facts_and_row_cache_exact_parity_and_bench() {
    use std::time::Instant;
    let _guard = proj_row_cache_test_lock();
    let now = 1_800_000_000u64;

    // Local hub: 111 projects, 14,710 threads (Backplane = p000 has 2,500 local threads + paired on 2 peers).
    let mut st = State::new();
    for p in 0..111usize {
        let pid = format!("p{p:03}");
        let title = if p == 0 { "Backplane".to_string() } else { format!("Proj {p:03}") };
        st.apply(&json!({"$":"ProjectCreated","id":pid,"title":title,"root":format!("/repo/{pid}"),"at":now - 10_000_000}));
    }
    let mut tid_n = 0usize;
    for p in 0..111usize {
        let pid = format!("p{p:03}");
        let n_th = if p == 0 { 2_500 } else { 111 };
        for j in 0..n_th {
            let tid = format!("t{tid_n:05}");
            tid_n += 1;
            let at = now - 60 - (j as u64) * 300;
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Task {tid}"),"at":at}));
            if j == 0 && p < 3 {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":at + 1}));
            } else {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":at + 1}));
                if j >= 5 {
                    st.apply(&json!({"$":"ThreadSettled","id":tid,"at":at + 2}));
                }
            }
        }
    }

    // Two paired peers: peer1 shares p000 ("Backplane") + p001 + has remote-only p_rem.
    // peer2 shares p000 ("Backplane") with a running remote thread.
    let mut far1 = State::new();
    far1.apply(&json!({"$":"ProjectCreated","id":"l1~p000","title":"Backplane","root":"/win/p000","at":now - 10_000_000}));
    far1.apply(&json!({"$":"ProjectCreated","id":"l1~p001","title":"Proj 001","root":"/win/p001","at":now - 10_000_000}));
    far1.apply(&json!({"$":"ProjectCreated","id":"l1~prem","title":"WinOnly","root":"/win/prem","at":now - 10_000_000}));
    for j in 0..12usize {
        let tid = format!("l1~rt{j:02}");
        let at = now - 30 - (j as u64) * 120;
        far1.apply(&json!({"$":"ThreadCreated","id":tid,"project":"l1~p000","title":format!("Win task {j}"),"at":at}));
        if j == 0 {
            far1.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":at + 1}));
        } else {
            far1.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":at + 1}));
        }
    }
    far1.apply(&json!({"$":"ThreadCreated","id":"l1~rem0","project":"l1~prem","title":"Win only work","at":now - 20}));
    far1.apply(&json!({"$":"TurnChanged","thread":"l1~rem0","state":"running","at":now - 19}));

    let mut far2 = State::new();
    far2.apply(&json!({"$":"ProjectCreated","id":"l2~p000","title":"Backplane","root":"/mac/p000","at":now - 10_000_000}));
    far2.apply(&json!({"$":"ThreadCreated","id":"l2~rt00","project":"l2~p000","title":"Mac build","at":now - 15}));
    far2.apply(&json!({"$":"TurnChanged","thread":"l2~rt00","state":"running","at":now - 14}));

    let far: Vec<(String, &State)> = vec![("win01".into(), &far1), ("mac01".into(), &far2)];
    let origin_fn = |id: &str| -> String {
        if id.ends_with("~p000") { "https://example.com/org/p000".into() }
        else if id.ends_with("~p001") { "https://example.com/org/p001".into() }
        else { String::new() }
    };
    let local_origin = |root: &str| -> String {
        if root.ends_with("/p000") { "https://example.com/org/p000".into() }
        else if root.ends_with("/p001") { "https://example.com/org/p001".into() }
        else { String::new() }
    };
    let merged = crate::present::merged::merged_projects_in(
        &st, &far, &|_| false, &origin_fn, &|_| String::new(), "desk", &[], &local_origin, &|_| String::new(),
    );
    let cm = crate::present::merged::CachedMerged::from_merged(&merged, &st, &far);
    let open: HashSet<String> = HashSet::new();
    let c = Ctx { hub: "local", now, query: "", open: &open, selected: "t00000" };

    // 1. Uncached reference
    set_proj_row_cache_disabled(true);
    let t_ref = Instant::now();
    let rows_ref = cm.hydrate(&st, &far);
    let (sec_ref, jump_ref, groups_ref, _, _) =
        build_and_jump_cached_with_page(&st, &rows_ref, &Value::Null, &c, None, None, None, None);
    let ref_ms = t_ref.elapsed().as_secs_f64() * 1000.0;

    // 2. Cold build with hydrate_lazy_all + build_and_jump_cached_with_page_lazy_far
    set_proj_row_cache_disabled(false);
    clear_proj_row_cache();
    let (mut rows_c1, def_c1) = cm.hydrate_lazy_all(&st, &far);
    assert!(def_c1.iter().all(|d| d.is_some()), "all unchanged local + paired projects should defer on hydrate_lazy_all");
    let (sec_c1, jump_c1, groups_c1, _, _) = build_and_jump_cached_with_page_lazy_far(
        &st, &far, &mut rows_c1, LazySource { cm: &cm, deferred: &def_c1 }, &Value::Null, &c, None, None, None, None,
    );
    assert_eq!(sec_c1, sec_ref, "paired cold sections parity mismatch");
    assert_eq!(jump_c1, jump_ref, "paired cold jump parity mismatch");
    assert_eq!(groups_c1, groups_ref, "paired cold groups parity mismatch");

    // 3. Second call warms ProjRowCache (2-hit admission) and hits ProjFactsCache for paired projects!
    let (mut rows_c2, def_c2) = cm.hydrate_lazy_all(&st, &far);
    let (sec_c2, jump_c2, groups_c2, _, _) = build_and_jump_cached_with_page_lazy_far(
        &st, &far, &mut rows_c2, LazySource { cm: &cm, deferred: &def_c2 }, &Value::Null, &c, None, None, None, None,
    );
    assert!(rows_c2.iter().all(|p| p.threads.is_empty()), "paired Backplane + all projects must stay unhydrated on ProjFactsCache hit");
    assert_eq!(sec_c2, sec_ref, "paired warm-1 sections parity mismatch");
    assert_eq!(jump_c2, jump_ref, "paired warm-1 jump parity mismatch");
    assert_eq!(groups_c2, groups_ref, "paired warm-1 groups parity mismatch");

    // 4. After launch.n.* + autosettle.report.*: proj_sidebar_global_rev stays unchanged -> 100% warm hit!
    let g_before = st.proj_sidebar_global_rev;
    st.apply(&json!({"$":"SettingSet","key":"launch.n.t00001","value":"2","at":now}));
    st.apply(&json!({"$":"SettingSet","key":"autosettle.report.t00001","value":now.to_string(),"at":now}));
    assert_eq!(st.proj_sidebar_global_rev, g_before, "launch.n.* and autosettle.report.* must not wipe proj_sidebar_global_rev");

    let t_warm = Instant::now();
    let (mut rows_w, def_w) = cm.hydrate_lazy_all(&st, &far);
    let (sec_w, jump_w, groups_w, _, _) = build_and_jump_cached_with_page_lazy_far(
        &st, &far, &mut rows_w, LazySource { cm: &cm, deferred: &def_w }, &Value::Null, &c, None, None, None, None,
    );
    let warm_ms = t_warm.elapsed().as_secs_f64() * 1000.0;
    assert!(rows_w.iter().all(|p| p.threads.is_empty()), "paired projects must stay deferred after launch.n/autosettle.report");
    assert_eq!(sec_w, sec_ref, "paired warm-2 sections parity mismatch");
    assert_eq!(jump_w, jump_ref, "paired warm-2 jump parity mismatch");
    assert_eq!(groups_w, groups_ref, "paired warm-2 groups parity mismatch");

    // 5. Single-project miss on p002: paired Backplane (2,500 threads) stays deferred & cached!
    st.apply(&json!({"$":"SettingSet","key":"summary.t02615","value":"updated","at":now}));
    let t_one = Instant::now();
    let (mut rows_one, def_one) = cm.hydrate_lazy_all(&st, &far);
    let (sec_one, jump_one, _, _, _) = build_and_jump_cached_with_page_lazy_far(
        &st, &far, &mut rows_one, LazySource { cm: &cm, deferred: &def_one }, &Value::Null, &c, None, None, None, None,
    );
    let one_ms = t_one.elapsed().as_secs_f64() * 1000.0;
    let bp_row = rows_one.iter().find(|p| p.name == "Backplane").unwrap();
    assert!(bp_row.threads.is_empty(), "paired Backplane must stay unhydrated when another project changes");
    set_proj_row_cache_disabled(true);
    let rows_ref2 = cm.hydrate(&st, &far);
    let (sec_ref2, jump_ref2, _, _, _) = build_and_jump_cached_with_page(&st, &rows_ref2, &Value::Null, &c, None, None, None, None);
    assert_eq!(sec_one, sec_ref2, "single-project miss sections parity mismatch");
    assert_eq!(jump_one, jump_ref2, "single-project miss jump parity mismatch");

    // 6. Time advances past ACTIVE: remote running threads expire via far_valid_until -> cache invalidates cleanly!
    set_proj_row_cache_disabled(false);
    let c_late = Ctx { hub: "local", now: now + ACTIVE + 100, query: "", open: &open, selected: "t00000" };
    let (mut rows_late, def_late) = cm.hydrate_lazy_all(&st, &far);
    let (sec_late, jump_late, _, _, _) = build_and_jump_cached_with_page_lazy_far(
        &st, &far, &mut rows_late, LazySource { cm: &cm, deferred: &def_late }, &Value::Null, &c_late, None, None, None, None,
    );
    set_proj_row_cache_disabled(true);
    let rows_late_ref = cm.hydrate(&st, &far);
    let (sec_late_ref, jump_late_ref, _, _, _) = build_and_jump_cached_with_page(&st, &rows_late_ref, &Value::Null, &c_late, None, None, None, None);
    assert_eq!(sec_late, sec_late_ref, "far_valid_until expiry sections parity mismatch");
    assert_eq!(jump_late, jump_late_ref, "far_valid_until expiry jump parity mismatch");

    eprintln!(
        "[bench paired present.sections+jump 14.7k threads / 111 projs / 2 peers] \
         uncached={ref_ms:.2}ms | warm_paired={warm_ms:.2}ms ({:.1}x) | other_proj_miss={one_ms:.2}ms ({:.1}x)",
        ref_ms / warm_ms.max(0.01),
        ref_ms / one_ms.max(0.01),
    );
    set_proj_row_cache_disabled(false);
    clear_proj_row_cache();
}

/// What tests running beside this one do in the same program: they draw sidebars of their own, more of them than the caches hold.
fn other_tests_draw() {
    std::thread::spawn(|| {
        for n in 0..5 {
            let mut st = State::new();
            for e in [pc("p1", "Other", "/w/other", NOW - 50), tc("t1", "p1", NOW - 40)] { assert!(st.apply(&e), "{n}: {e}"); }
            let (open, rows) = (HashSet::new(), merged_projects(&st, &[], &|_| false, &|_| String::new(), "desk", &[]));
            let c = Ctx { hub: "other", now: NOW, query: "", open: &open, selected: "t1" };
            for _ in 0..2 { let _ = build_and_jump_cached_with_page(&st, &rows, &Value::Null, &c, None, None, None, None); }
        }
    }).join().unwrap();
}

#[test]
fn peer_update_preserves_local_and_other_paired_projects_cache() {
    use std::time::Instant;
    let _guard = proj_row_cache_test_lock();
    clear_proj_row_cache();
    let now = 1_780_000_000u64;
    let mut st = State::new();
    st.apply(&json!({"$":"SettingSet","key":"sidebar.attention","value":"off","at":1}));
    // 111 local projects (15,000 threads): p000 (Backplane, paired with win01 + mac01), p001 (Partner, paired with win01), p002..p110 (109 local-only)
    let mut tid = 0usize;
    for pi in 0..111usize {
        let pid = format!("p{pi:03}");
        let title = match pi { 0 => "Backplane".into(), 1 => "Partner".into(), _ => format!("LocalProj{pi:03}") };
        st.apply(&json!({"$":"ProjectCreated","id":pid,"title":title,"root":format!("/work/{pid}"),"at":now - 10_000_000 + pi as u64}));
        let n_th = if pi == 0 { 2500 } else if pi == 1 { 250 } else { 112 };
        for j in 0..n_th {
            let id = format!("t{tid:05}");
            let at = now - 3600 - (j as u64 * 10);
            st.apply(&json!({"$":"ThreadCreated","id":id,"project":pid,"title":format!("Thread {tid}"),"at":at}));
            if j == 0 && pi < 4 {
                st.apply(&json!({"$":"TurnChanged","thread":id,"state":"running","at":now - 30}));
            }
            tid += 1;
        }
    }
    let mut far1 = State::new();
    far1.apply(&json!({"$":"ProjectCreated","id":"l1~p000","title":"Backplane","root":"/win/p000","at":now - 10_000_000}));
    far1.apply(&json!({"$":"ProjectCreated","id":"l1~p001","title":"Partner","root":"/win/p001","at":now - 10_000_000}));
    far1.apply(&json!({"$":"ProjectCreated","id":"l1~prem","title":"WinOnly","root":"/win/prem","at":now - 10_000_000}));
    for j in 0..40usize {
        far1.apply(&json!({"$":"ThreadCreated","id":format!("l1~rt0_{j}"),"project":"l1~p000","title":format!("Win BP {j}"),"at":now - 120 - j as u64 * 60}));
        far1.apply(&json!({"$":"ThreadCreated","id":format!("l1~rt1_{j}"),"project":"l1~p001","title":format!("Win Partner {j}"),"at":now - 120 - j as u64 * 60}));
    }
    far1.apply(&json!({"$":"ThreadCreated","id":"l1~rem0","project":"l1~prem","title":"Win only task","at":now - 20}));
    far1.apply(&json!({"$":"TurnChanged","thread":"l1~rem0","state":"running","at":now - 19}));

    let mut far2 = State::new();
    far2.apply(&json!({"$":"ProjectCreated","id":"l2~p000","title":"Backplane","root":"/mac/p000","at":now - 10_000_000}));
    far2.apply(&json!({"$":"ThreadCreated","id":"l2~rt00","project":"l2~p000","title":"Mac build","at":now - 15}));
    far2.apply(&json!({"$":"TurnChanged","thread":"l2~rt00","state":"running","at":now - 14}));

    let origin_fn = |id: &str| -> String {
        if id.ends_with("~p000") { "https://example.com/org/p000".into() }
        else if id.ends_with("~p001") { "https://example.com/org/p001".into() }
        else { String::new() }
    };
    let local_origin = |root: &str| -> String {
        if root.ends_with("/p000") { "https://example.com/org/p000".into() }
        else if root.ends_with("/p001") { "https://example.com/org/p001".into() }
        else { String::new() }
    };
    let open: HashSet<String> = HashSet::new();
    let c = Ctx { hub: "local", now, query: "", open: &open, selected: "t00000" };

    // Build CachedMerged and warm both ProjFactsCache and ProjRowCache (2-hit admission).
    let cm = {
        let far: Vec<(String, &State)> = vec![("win01".into(), &far1), ("mac01".into(), &far2)];
        let merged = crate::present::merged::merged_projects_in(
            &st, &far, &|_| false, &origin_fn, &|_| String::new(), "desk", &[], &local_origin, &|_| String::new(),
        );
        crate::present::merged::CachedMerged::from_merged(&merged, &st, &far)
    };
    {
        let far: Vec<(String, &State)> = vec![("win01".into(), &far1), ("mac01".into(), &far2)];
        for _ in 0..2 {
            let (mut rows, def) = cm.hydrate_lazy_all(&st, &far);
            let _ = build_and_jump_cached_with_page_lazy_far(
                &st, &far, &mut rows, LazySource { cm: &cm, deferred: &def }, &Value::Null, &c, None, None, None, None,
            );
        }
    }

    // 1. Peer win01 updates remote-only project `l1~prem` (bumps far1.sidebar_rev + far1.proj_sidebar_rev("l1~prem")).
    far1.apply(&json!({"$":"TurnChanged","thread":"l1~rem0","state":"completed","at":now - 5}));
    {
        let far: Vec<(String, &State)> = vec![("win01".into(), &far1), ("mac01".into(), &far2)];
        let t_peer_churn = Instant::now();
        let (mut rows, def) = cm.hydrate_lazy_all(&st, &far);
        let (sec, jump, groups, _, _) = build_and_jump_cached_with_page_lazy_far(
            &st, &far, &mut rows, LazySource { cm: &cm, deferred: &def }, &Value::Null, &c, None, None, None, None,
        );
        let peer_churn_ms = t_peer_churn.elapsed().as_secs_f64() * 1000.0;

        // ALL 109 local-only projects AND both unchanged paired projects (Backplane, Partner) MUST stay unhydrated!
        for p in &rows {
            if p.name != "WinOnly" {
                assert!(p.threads.is_empty(), "project {} must stay unhydrated when win01 updates WinOnly", p.name);
            } else {
                assert!(!p.threads.is_empty(), "changed remote project WinOnly must hydrate and recompute");
            }
        }
        set_proj_row_cache_disabled(true);
        let t_ref = Instant::now();
        let rows_ref = cm.hydrate(&st, &far);
        let (sec_ref, jump_ref, groups_ref, _, _) = build_and_jump_cached_with_page(
            &st, &rows_ref, &Value::Null, &c, None, None, None, None,
        );
        let ref_ms = t_ref.elapsed().as_secs_f64() * 1000.0;
        set_proj_row_cache_disabled(false);
        assert_eq!(sec, sec_ref, "peer remote-only update sections parity mismatch");
        assert_eq!(jump, jump_ref, "peer remote-only update jump parity mismatch");
        assert_eq!(groups, groups_ref, "peer remote-only update groups parity mismatch");
        eprintln!(
            "[bench peer far.sidebar_rev churn 15k threads / 111 projs / 2 peers] \
             uncached={ref_ms:.2}ms | per_proj_far_cache={peer_churn_ms:.2}ms ({:.1}x)",
            ref_ms / peer_churn_ms.max(0.01),
        );
    }

    other_tests_draw();
    // 2. Peer win01 updates paired project `l1~p001` ("Partner"): Backplane + all 109 local-only stay cached, Partner recomputes!
    far1.apply(&json!({"$":"TurnChanged","thread":"l1~rt1_0","state":"running","at":now - 3}));
    {
        let far: Vec<(String, &State)> = vec![("win01".into(), &far1), ("mac01".into(), &far2)];
        let (mut rows, def) = cm.hydrate_lazy_all(&st, &far);
        let (sec, jump, groups, _, _) = build_and_jump_cached_with_page_lazy_far(
            &st, &far, &mut rows, LazySource { cm: &cm, deferred: &def }, &Value::Null, &c, None, None, None, None,
        );
        for p in &rows {
            if p.name != "Partner" && p.name != "WinOnly" {
                assert!(p.threads.is_empty(), "project {} must stay unhydrated when win01 updates Partner", p.name);
            } else if p.name == "Partner" {
                assert!(!p.threads.is_empty(), "changed paired project Partner must hydrate and recompute");
            }
        }
        set_proj_row_cache_disabled(true);
        let rows_ref = cm.hydrate(&st, &far);
        let (sec_ref, jump_ref, groups_ref, _, _) = build_and_jump_cached_with_page(
            &st, &rows_ref, &Value::Null, &c, None, None, None, None,
        );
        set_proj_row_cache_disabled(false);
        assert_eq!(sec, sec_ref, "peer paired update sections parity mismatch");
        assert_eq!(jump, jump_ref, "peer paired update jump parity mismatch");
        assert_eq!(groups, groups_ref, "peer paired update groups parity mismatch");
    }

    // 3. Active snooze on mac01 (far2) only bypasses caching for projects referencing mac01 (Backplane);
    //    all 109 local-only projects AND Partner (win01-only) stay cached!
    let cm3 = {
        let far: Vec<(String, &State)> = vec![("win01".into(), &far1), ("mac01".into(), &far2)];
        let merged = crate::present::merged::merged_projects_in(
            &st, &far, &|_| false, &origin_fn, &|_| String::new(), "desk", &[], &local_origin, &|_| String::new(),
        );
        crate::present::merged::CachedMerged::from_merged(&merged, &st, &far)
    };
    far2.apply(&json!({"$":"SettingSet","key":"snooze.l2~rt00","value":(now + 3600).to_string(),"at":now}));
    {
        let far: Vec<(String, &State)> = vec![("win01".into(), &far1), ("mac01".into(), &far2)];
        let (mut rows, def) = cm3.hydrate_lazy_all(&st, &far);
        let (sec, jump, groups, _, _) = build_and_jump_cached_with_page_lazy_far(
            &st, &far, &mut rows, LazySource { cm: &cm3, deferred: &def }, &Value::Null, &c, None, None, None, None,
        );
        for p in &rows {
            if p.name != "Backplane" {
                assert!(p.threads.is_empty(), "project {} must stay cached when mac01 has an active snooze", p.name);
            } else {
                assert!(!p.threads.is_empty(), "Backplane (on mac01) must bypass cache when mac01 has an active snooze");
            }
        }
        set_proj_row_cache_disabled(true);
        let rows_ref = cm3.hydrate(&st, &far);
        let (sec_ref, jump_ref, groups_ref, _, _) = build_and_jump_cached_with_page(
            &st, &rows_ref, &Value::Null, &c, None, None, None, None,
        );
        set_proj_row_cache_disabled(false);
        assert_eq!(sec, sec_ref, "peer snooze sections parity mismatch");
        assert_eq!(jump, jump_ref, "peer snooze jump parity mismatch");
        assert_eq!(groups, groups_ref, "peer snooze groups parity mismatch");
    }

    set_proj_row_cache_disabled(false);
    clear_proj_row_cache();
}

#[test]
fn proj_row_cache_swarm_patch_and_ended_index_jump_parity() {
    let _guard = proj_row_cache_test_lock();
    let now: u64 = 1_780_000_000;
    let mut st = State::new();
    st.apply(&json!({"$":"SettingSet","key":"sidebar.attention","value":"off","at":now - 5000}));
    st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Mega","root":"/home/user/mega","at":now - 10_000}));
    st.apply(&json!({"$":"ProjectCreated","id":"p2","title":"Folded","root":"/home/user/folded","at":now - 9_000}));
    st.apply(&json!({"$":"SettingSet","key":"sidebar.fold.desk/p2","value":(now - 500).to_string(),"at":now - 500}));
    for ti in 0..24usize {
        let tid = format!("t1_{ti:02}");
        st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p1","title":format!("Work {ti}"),"at":now - 1000 - ti as u64 * 10}));
        st.apply(&json!({"$":"TurnChanged","thread":tid,"state":if ti < 6 { "running" } else { "completed" },"at":now - 500 - ti as u64 * 10}));
    }
    for ti in 0..20usize {
        let tid = format!("t2_{ti:02}");
        st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p2","title":format!("Folded {ti}"),"at":now - 1000 - ti as u64 * 10}));
        st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":now - 500 - ti as u64 * 10}));
    }
    // Live swarms in both unfolded p1 and folded p2 + ended swarms + chats
    st.apply(&json!({"$":"ThreadCreated","id":"swm1","project":"p1","title":"Swarm 1 worker","at":now - 200}));
    st.apply(&json!({"$":"TurnChanged","thread":"swm1","state":"running","at":now - 30}));
    st.apply(&json!({"$":"RoomSet","id":"sw_live_1","name":"Live 1","kind":"swarm","project":"p1","state":"active","members":"thread:swm1","at":now - 30}));

    st.apply(&json!({"$":"ThreadCreated","id":"swm2","project":"p2","title":"Swarm 2 worker","at":now - 200}));
    st.apply(&json!({"$":"TurnChanged","thread":"swm2","state":"running","at":now - 25}));
    st.apply(&json!({"$":"RoomSet","id":"sw_live_2","name":"Live 2","kind":"swarm","project":"p2","state":"active","members":"thread:swm2","at":now - 25}));

    for ei in 0..10usize {
        let state = if ei % 2 == 0 { "done" } else { "stopped" };
        let at = now - if ei < 3 { 600 * (ei as u64 + 1) } else { 86_400 * 5 + ei as u64 * 100 };
        st.apply(&json!({"$":"RoomSet","id":format!("sw_end_{ei}"),"name":format!("Ended {ei}"),"kind":"swarm","project":"p1","state":state,"members":"thread:t1_00","at":at}));
    }
    for ci in 0..12usize {
        let cid = format!("chat_{ci:02}");
        st.apply(&json!({"$":"ThreadCreated","id":cid,"project":"chats","title":format!("Chat {ci}"),"at":now - 400 - ci as u64 * 100}));
        if ci >= 2 {
            st.apply(&json!({"$":"ThreadSettled","id":cid,"manual":true,"at":now - 400 - ci as u64 * 100}));
        }
    }
    st.rebuild_pebble_index();

    let far: Vec<(String, &State)> = vec![];
    let merged0 = crate::present::merged::merged_projects_in(
        &st, &far, &|_| false, &|_| String::new(), &|_| String::new(), "desk", &[], &|_| String::new(), &|_| String::new(),
    );
    let cm = crate::present::merged::CachedMerged::from_merged(&merged0, &st, &far);
    let open = HashSet::new();

    set_proj_row_cache_disabled(false);
    clear_proj_row_cache();
    // Warm ProjRowCache (2-hit admission)
    for _ in 0..2 {
        let c = Ctx { hub: "h1", now, query: "", open: &open, selected: "t1_00" };
        let (mut rows, def) = cm.hydrate_lazy(&st, &far);
        let _ = build_and_jump_cached_with_page_lazy_far(&st, &far, &mut rows, LazySource { cm: &cm, deferred: &def }, &Value::Null, &c, None, None, None, None);
    }

    // A folded project lists no swarm, even one at work, but still counts it; an unfolded one lists its own
    {
        let c = Ctx { hub: "h1", now, query: "", open: &open, selected: "t1_00" };
        let rows = cm.hydrate(&st, &far);
        let (sec, _, _, _, _) = build_and_jump_cached_with_page(&st, &rows, &Value::Null, &c, None, None, None, None);
        let all: Vec<&Value> = sec.as_array().unwrap().iter().flat_map(|s| s["rows"].as_array().unwrap()).collect();
        let row = |t: &str| *all.iter().find(|r| r["title"] == t && r["swarms"].is_array()).unwrap();
        assert_eq!(row("Folded")["folded"], true);
        assert_eq!(row("Folded")["swarms"], json!([]));
        assert_eq!(row("Folded")["running"], 2, "the member at work and its swarm");
        assert_eq!(row("Mega")["swarms"].as_array().unwrap().len(), 1);
    }

    // Mutate live swarms: swm1 fails (word -> failed, needsCount +1, running -1), swm2 completes (idle on folded p2)
    st.apply(&json!({"$":"TurnChanged","thread":"swm1","state":"failed","at":now + 2}));
    st.apply(&json!({"$":"TurnChanged","thread":"swm2","state":"completed","at":now + 3}));
    let c2 = Ctx { hub: "h1", now: now + 5, query: "", open: &open, selected: "t1_00" };

    let (mut rows_cached, def_cached) = cm.hydrate_lazy(&st, &far);
    let (sec_patched, jump_patched, _, _, _) = build_and_jump_cached_with_page_lazy_far(
        &st, &far, &mut rows_cached, LazySource { cm: &cm, deferred: &def_cached }, &Value::Null, &c2, None, None, None, None,
    );

    set_proj_row_cache_disabled(true);
    let rows_ref = cm.hydrate(&st, &far);
    let (sec_cold, jump_cold, _, _, _) = build_and_jump_cached_with_page(
        &st, &rows_ref, &Value::Null, &c2, None, None, None, None,
    );
    set_proj_row_cache_disabled(false);
    clear_proj_row_cache();

    assert_eq!(sec_patched, sec_cold, "swarm-patched ProjRowCache sections must match cold rebuild byte-for-byte");
    assert_eq!(jump_patched, jump_cold, "EndedSwarmIndex + deferred chats jump must match cold jump byte-for-byte");
}

#[test]
fn project_page_cache_parity_and_invalidation_matrix() {
    let _guard = proj_row_cache_test_lock();
    let now: u64 = 1_750_000_000;
    let mut st = State::new();
    st.lean = true;
    st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Alpha","root":"/tmp/alpha-ppage-test","at":now - 10_000}));
    st.apply(&json!({"$":"ProjectCreated","id":"p2","title":"Beta","root":"/tmp/beta-ppage-test","at":now - 10_000}));
    // Populate p1 with running, needs, recent, and >PAGE+5 done threads so Older (m) appears.
    for i in 0..80usize {
        let tid = format!("t1_{i:03}");
        let at = now - 7_200 - i as u64 * 120;
        st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p1","title":format!("Task {i}"),"at":at}));
        if i == 0 {
            st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":now - 30}));
        } else if i == 1 {
            st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"failed","at":now - 45}));
        } else if i < 10 {
            st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":now - 300 - i as u64 * 60}));
        } else {
            st.apply(&json!({"$":"ThreadSettled","id":tid,"manual":true,"at":at}));
        }
    }
    for i in 0..5usize {
        let tid = format!("t2_{i:02}");
        st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p2","title":format!("Other {i}"),"at":now - 500 - i as u64 * 30}));
    }
    // Live swarm + ended swarms on p1
    st.apply(&json!({"$":"ThreadCreated","id":"sw1_m","project":"p1","title":"Swarm worker","at":now - 120}));
    st.apply(&json!({"$":"TurnChanged","thread":"sw1_m","state":"running","at":now - 20}));
    st.apply(&json!({"$":"RoomSet","id":"sw_live","name":"Live Swarm","kind":"swarm","project":"p1","state":"active","members":"thread:sw1_m","at":now - 20}));
    for ei in 0..4usize {
        let state = if ei % 2 == 0 { "done" } else { "stopped" };
        st.apply(&json!({"$":"RoomSet","id":format!("sw_end_{ei}"),"name":format!("Ended {ei}"),"kind":"swarm","project":"p1","state":state,"members":"thread:t1_010","at":now - 5000 - ei as u64 * 100}));
    }
    // Unrelated ended swarm on p2 + non-swarm room (must not invalidate p1's page cache on RoomPosted)
    st.apply(&json!({"$":"RoomSet","id":"sw_p2","name":"P2 Swarm","kind":"swarm","project":"p2","state":"done","members":"thread:t2_00","at":now - 4000}));
    st.apply(&json!({"$":"RoomSet","id":"r_chat","name":"general","at":now - 4000}));
    st.rebuild_pebble_index();

    // Paired/far peer with a mirror of p1
    let mut far_st = State::new();
    far_st.lean = true;
    far_st.apply(&json!({"$":"ProjectCreated","id":"fp1","title":"Alpha","root":"/tmp/alpha-ppage-test","at":now - 10_000}));
    far_st.apply(&json!({"$":"ThreadCreated","id":"ft1","project":"fp1","title":"Remote work","at":now - 400}));
    far_st.apply(&json!({"$":"TurnChanged","thread":"ft1","state":"completed","at":now - 400}));
    far_st.rebuild_pebble_index();

    let build_cm = |s: &State, f: &[(String, &State)]| {
        let far_origin = |id: &str| {
            if id == "fp1" { "https://example.com/org/alpha".to_string() } else { String::new() }
        };
        let local_origin = |root: &str| {
            if root == "/tmp/alpha-ppage-test" { "https://example.com/org/alpha".to_string() } else { String::new() }
        };
        let merged = crate::present::merged::merged_projects_in(
            s, f, &|_| false, &far_origin, &|_| String::new(), "desk", &[], &local_origin, &|_| String::new(),
        );
        let key = merged.iter().find(|p| p.here.as_deref() == Some("p1")).unwrap().key.to_string();
        (crate::present::merged::CachedMerged::from_merged(&merged, s, f), key)
    };

    let assert_exact_parity = |label: &str, s: &State, f: &[(String, &State)], cm: &crate::present::merged::CachedMerged, pkey: &str, done_open: bool, c: &Ctx| -> CachedPageOut {
        let (mut rows_cached, def) = cm.hydrate_lazy_all(s, f);
        let (_, _, _, _, page_out) = build_and_jump_cached_with_page_lazy_far_shared(
            s, f, &mut rows_cached, LazySource { cm, deferred: &def }, &Value::Null, c, Some(Value::Null), Some(Value::Null), Some(Value::Null), Some((pkey, done_open)),
        );
        let page_out = page_out.expect("page_out");
        let rows_ref = cm.hydrate(s, f);
        let mut expected = page(s, &rows_ref, pkey, c, done_open);
        // `*_shared` sets `project.usage` to `Value::Null` (overwritten by `hydrate_project_page_cached`).
        if let Some(proj) = expected.get_mut("project").and_then(Value::as_object_mut) {
            proj.insert("usage".into(), Value::Null);
        }
        assert_eq!(*page_out.value, expected, "shared cached page parity failed for: {label}");
        // Also verify non-shared `build_and_jump_cached_with_page_lazy_far` preserves exact `usage`!
        let (mut rows_full, def_full) = cm.hydrate_lazy_all(s, f);
        let (_, _, _, _, page_full) = build_and_jump_cached_with_page_lazy_far(
            s, f, &mut rows_full, LazySource { cm, deferred: &def_full }, &Value::Null, c, Some(Value::Null), Some(Value::Null), Some(Value::Null), Some((pkey, done_open)),
        );
        let expected_full = page(s, &rows_ref, pkey, c, done_open);
        assert_eq!(page_full.unwrap(), expected_full, "full cached page parity failed for: {label}");
        page_out
    };

    set_proj_row_cache_disabled(false);
    clear_proj_row_cache();
    let far_vec: Vec<(String, &State)> = vec![("peer1".to_string(), &far_st)];
    let (cm0, pkey) = build_cm(&st, &far_vec);
    let mut open = HashSet::new();
    let c0 = Ctx { hub: "h1", now, query: "", open: &open, selected: "" };

    // 1. Cold miss -> populates PROJECT_PAGE_CACHE and ProjFactsCache
    let out1 = assert_exact_parity("cold", &st, &far_vec, &cm0, &pkey, false, &c0);

    // 2. Unrelated project + room mutations (p2 thread + TurnChanged + non-swarm RoomPosted) -> MUST hit PROJECT_PAGE_CACHE with IDENTICAL base_id AND skip p1 hydration!
    st.apply(&json!({"$":"ThreadCreated","id":"t2_new","project":"p2","title":"Unrelated","at":now + 1}));
    st.apply(&json!({"$":"TurnChanged","thread":"t2_new","state":"running","at":now + 1}));
    st.apply(&json!({"$":"RoomPosted","room":"r_chat","msg":"m1","from":"bot","text":"hi","at":now + 1}));
    let (cm_unrel, _) = build_cm(&st, &far_vec);
    let (mut rows_hit, def_hit) = cm_unrel.hydrate_lazy_all(&st, &far_vec);
    let p1_idx = rows_hit.iter().position(|p| p.key == pkey).unwrap();
    let (_, _, _, _, out2_opt) = build_and_jump_cached_with_page_lazy_far_shared(
        &st, &far_vec, &mut rows_hit, LazySource { cm: &cm_unrel, deferred: &def_hit }, &Value::Null, &c0, Some(Value::Null), Some(Value::Null), Some(Value::Null), Some((&pkey, false)),
    );
    let out2 = out2_opt.unwrap();
    assert_eq!(out2.base_id, out1.base_id, "unrelated project change must preserve exact base_id");
    assert!(std::sync::Arc::ptr_eq(&out2.value, &out1.value), "unrelated project change must reuse exact Arc<Value>");
    assert!(rows_hit[p1_idx].threads.is_empty(), "p1 threads must NOT be hydrated when PROJECT_PAGE_CACHE + ProjFactsCache hit");

    // 3. `done_open` and `older_open` toggles
    let out_done = assert_exact_parity("done_open=true", &st, &far_vec, &cm_unrel, &pkey, true, &c0);
    assert_ne!(out_done.base_id, out1.base_id);
    open.insert("page-older".to_string());
    let c_older = Ctx { hub: "h1", now, query: "", open: &open, selected: "" };
    let out_older = assert_exact_parity("done_open=true,older_open=true", &st, &far_vec, &cm_unrel, &pkey, true, &c_older);
    assert_ne!(out_older.base_id, out_done.base_id);
    open.clear();

    // 4. Viewed-project thread change -> invalidates
    st.apply(&json!({"$":"ThreadCreated","id":"t1_fresh","project":"p1","title":"Fresh work","at":now + 2}));
    let (cm_t1, _) = build_cm(&st, &far_vec);
    let c_t1 = Ctx { hub: "h1", now: now + 2, query: "", open: &open, selected: "" };
    let out_t1 = assert_exact_parity("viewed project thread created", &st, &far_vec, &cm_t1, &pkey, false, &c_t1);
    assert_ne!(out_t1.base_id, out1.base_id);

    // 5. Live swarm change on viewed project (late key mismatch -> on-demand fallback hydration)
    st.apply(&json!({"$":"TurnChanged","thread":"sw1_m","state":"failed","at":now + 3}));
    let (cm_sw, _) = build_cm(&st, &far_vec);
    let c_sw = Ctx { hub: "h1", now: now + 3, query: "", open: &open, selected: "" };
    let out_sw = assert_exact_parity("live swarm state change", &st, &far_vec, &cm_sw, &pkey, false, &c_sw);
    assert_ne!(out_sw.base_id, out_t1.base_id);

    // 6. Ended swarm added to viewed project
    st.apply(&json!({"$":"RoomSet","id":"sw_end_new","name":"Ended New","kind":"swarm","project":"p1","state":"done","members":"thread:t1_010","at":now + 4}));
    let (cm_esw, _) = build_cm(&st, &far_vec);
    let out_esw = assert_exact_parity("ended swarm added", &st, &far_vec, &cm_esw, &pkey, false, &c_sw);
    assert_ne!(out_esw.base_id, out_sw.base_id);

    // 7. Pin, group, wait, and archived/quiet changes
    st.apply(&json!({"$":"SettingSet","key":format!("sidebar.pin.{pkey}"),"value":format!("{}", now + 5)}));
    let out_pin = assert_exact_parity("pin toggled", &st, &far_vec, &cm_esw, &pkey, false, &c_sw);
    assert_ne!(out_pin.base_id, out_esw.base_id);

    st.apply(&json!({"$":"SettingSet","key":format!("sidebar.group.of.{pkey}"),"value":"custom:hw"}));
    st.apply(&json!({"$":"SettingSet","key":"sidebar.group.name.custom:hw","value":"Hardware"}));
    let out_grp = assert_exact_parity("group moved", &st, &far_vec, &cm_esw, &pkey, false, &c_sw);
    assert_ne!(out_grp.base_id, out_pin.base_id);

    st.apply(&json!({"$":"SettingSet","key":format!("sidebar.wait.{pkey}"),"value":format!("fab|{}|{}", now + 5, now + 86_400)}));
    let out_wait = assert_exact_parity("wait set", &st, &far_vec, &cm_esw, &pkey, false, &c_sw);
    assert_ne!(out_wait.base_id, out_grp.base_id);

    st.apply(&json!({"$":"SettingSet","key":format!("sidebar.archived.{pkey}"),"value":format!("{}", now + 100)}));
    let out_arch = assert_exact_parity("archived/quiet set", &st, &far_vec, &cm_esw, &pkey, false, &c_sw);
    assert_ne!(out_arch.base_id, out_wait.base_id);

    // 8. Search query and active snooze bypass cache
    let c_q = Ctx { hub: "h1", now: now + 3, query: "Fresh", open: &open, selected: "" };
    let _ = assert_exact_parity("search query", &st, &far_vec, &cm_esw, &pkey, false, &c_q);

    st.apply(&json!({"$":"SettingSet","key":"sidebar.snooze.t1_fresh","value":format!("{}", now + 3600)}));
    let _ = assert_exact_parity("active snooze", &st, &far_vec, &cm_esw, &pkey, false, &c_sw);
    st.apply(&json!({"$":"SettingSet","key":"sidebar.snooze.t1_fresh","value":"0"}));

    // 9. `ago` boundary expiry (`now >= valid_until`)
    let out_pre_exp = assert_exact_parity("before ago expiry", &st, &far_vec, &cm_esw, &pkey, false, &c_sw);
    assert!(out_pre_exp.valid_until > c_sw.now && out_pre_exp.valid_until <= c_sw.now + 60);
    let c_exp = Ctx { hub: "h1", now: out_pre_exp.valid_until, query: "", open: &open, selected: "" };
    let out_exp = assert_exact_parity("at ago expiry", &st, &far_vec, &cm_esw, &pkey, false, &c_exp);
    assert_ne!(out_exp.base_id, out_pre_exp.base_id);

    // 10. Paired/far mirror thread mutation invalidates
    far_st.apply(&json!({"$":"ThreadCreated","id":"ft2","project":"fp1","title":"Remote fresh","at":c_exp.now + 1}));
    let far_vec2: Vec<(String, &State)> = vec![("peer1".to_string(), &far_st)];
    let (cm_far, _) = build_cm(&st, &far_vec2);
    let c_far = Ctx { hub: "h1", now: c_exp.now + 1, query: "", open: &open, selected: "" };
    let out_far = assert_exact_parity("far mirror mutation", &st, &far_vec2, &cm_far, &pkey, false, &c_far);
    assert_ne!(out_far.base_id, out_exp.base_id);

    clear_proj_row_cache();
}

#[test]
fn proj_row_cache_hits_swarm_patch_on_live_swarm_turn_change_with_parity() {
    let _guard = proj_row_cache_test_lock();
    let now: u64 = 1_785_000_000;
    let mut st = State::new();
    st.apply(&json!({"$":"SettingSet","key":"sidebar.attention","value":"off","at":now - 5000}));
    st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"Backplane","root":"/home/user/backplane","at":now - 10_000}));
    for ti in 0..24usize {
        let tid = format!("t1_{ti:02}");
        st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p1","title":format!("Work {ti}"),"at":now - 1000 - ti as u64 * 10}));
        st.apply(&json!({"$":"TurnChanged","thread":tid,"state":if ti < 3 { "running" } else { "completed" },"at":now - 500 - ti as u64 * 10}));
    }
    // Two live swarms on p1 with 6 members total; members transition Running <-> Completed
    for mi in 0..6usize {
        let mid = format!("swm_{mi}");
        st.apply(&json!({"$":"ThreadCreated","id":mid,"project":"p1","title":format!("Swarm member {mi}"),"at":now - 200}));
        st.apply(&json!({"$":"TurnChanged","thread":mid,"state":if mi < 4 { "running" } else { "completed" },"at":now - 30}));
    }
    st.apply(&json!({"$":"RoomSet","id":"sw_a","name":"Swarm A","kind":"swarm","project":"p1","state":"active","members":"thread:swm_0\nthread:swm_1\nthread:swm_2","at":now - 30}));
    st.apply(&json!({"$":"RoomSet","id":"sw_b","name":"Swarm B","kind":"swarm","project":"p1","state":"active","members":"thread:swm_3\nthread:swm_4\nthread:swm_5","at":now - 25}));
    st.rebuild_pebble_index();

    let far: Vec<(String, &State)> = vec![];
    let merged0 = crate::present::merged::merged_projects_in(
        &st, &far, &|_| false, &|_| String::new(), &|_| String::new(), "desk", &[], &|_| String::new(), &|_| String::new(),
    );
    let cm = crate::present::merged::CachedMerged::from_merged(&merged0, &st, &far);
    let open = HashSet::new();

    set_proj_row_cache_disabled(false);
    clear_proj_row_cache();
    // Warm ProjRowCache (2-hit admission)
    for _ in 0..2 {
        let c = Ctx { hub: "h1", now, query: "", open: &open, selected: "t1_00" };
        let (mut rows, def) = cm.hydrate_lazy(&st, &far);
        let _ = build_and_jump_cached_with_page_lazy_far(&st, &far, &mut rows, LazySource { cm: &cm, deferred: &def }, &Value::Null, &c, None, None, None, None);
    }

    let check_transition = |st: &mut State, member: &str, state_str: &str, at: u64, sel: &str, expect_patch_hit: bool, label: &str| {
        st.apply(&json!({"$":"TurnChanged","thread":member,"state":state_str,"at":at}));
        let c = Ctx { hub: "h1", now: at, query: "", open: &open, selected: sel };
        let hits_before = proj_row_swarm_patch_hits();
        let (mut rows_cached, def_cached) = cm.hydrate_lazy(st, &far);
        let (sec_cached, jump_cached, _, _, _) = build_and_jump_cached_with_page_lazy_far(
            st, &far, &mut rows_cached, LazySource { cm: &cm, deferred: &def_cached }, &Value::Null, &c, None, None, None, None,
        );
        let hits_after = proj_row_swarm_patch_hits();
        if expect_patch_hit {
            assert!(hits_after > hits_before, "{label}: expected ProjRowCache swarm in-place patch hit, got {hits_before} -> {hits_after}");
        } else {
            assert_eq!(hits_after, hits_before, "{label}: expected ProjRowCache swarm patch bypass when live swarm member is selected");
        }
        set_proj_row_cache_disabled(true);
        let rows_ref = cm.hydrate(st, &far);
        let (sec_cold, jump_cold, _, _, _) = build_and_jump_cached_with_page(
            st, &rows_ref, &Value::Null, &c, None, None, None, None,
        );
        set_proj_row_cache_disabled(false);
        assert_eq!(sec_cached, sec_cold, "{label}: sections parity mismatch");
        assert_eq!(jump_cached, jump_cold, "{label}: jump parity mismatch");
    };

    // 1. swm_0 completes while swm_1/swm_2 still run (running_count_unsnoozed -1, sw_running unchanged) -> MUST hit patch!
    check_transition(&mut st, "swm_0", "completed", now + 2, "t1_00", true, "swm_0 completed (sw_running unchanged)");
    // 2. swm_3 completes (only running member of sw_b: both running_count_unsnoozed -1 AND sw_running -1) -> MUST hit patch!
    check_transition(&mut st, "swm_3", "completed", now + 4, "t1_00", true, "swm_3 completed (sw_running -1)");
    // 3. swm_3 restarts -> MUST hit patch!
    check_transition(&mut st, "swm_3", "running", now + 6, "t1_00", true, "swm_3 running (sw_running +1)");
    // 4. swm_0 fails -> MUST hit patch!
    check_transition(&mut st, "swm_0", "failed", now + 8, "t1_00", true, "swm_0 failed");
    // 5. When a live swarm member IS c.selected: warm for sel="swm_1", then mutate swm_1 -> bypasses patch and keeps parity!
    for _ in 0..2 {
        let c = Ctx { hub: "h1", now: now + 9, query: "", open: &open, selected: "swm_1" };
        let (mut rows, def) = cm.hydrate_lazy(&st, &far);
        let _ = build_and_jump_cached_with_page_lazy_far(&st, &far, &mut rows, LazySource { cm: &cm, deferred: &def }, &Value::Null, &c, None, None, None, None);
    }
    check_transition(&mut st, "swm_1", "completed", now + 10, "swm_1", false, "selected live swarm member completed");

    clear_proj_row_cache();
}

#[test]
fn orphaned_running_task_child_surfaces_in_running_and_project_rows() {
    // 1. Delegated child whose task finished (`TaskStateSet` -> done) and later runs a follow-up turn while its
    //    parent thread is completed/idle (neither live nor pinned): child must surface in Focus -> Running
    //    so the project does not display "1 running" with zero reachable rows.
    let s_orphan = st(&[
        pc("p1", "Example", "/w/example", NOW - DAY),
        tc("t_parent", "p1", NOW - 300),
        turn("t_parent", "completed", NOW - 200),
        tc("t_child", "p1", NOW - 100),
        json!({"$":"TaskDelegated","task":"tk1","parent":"t_parent","child":"t_child","depth":1,"at":NOW - 100}),
        json!({"$":"TaskStateSet","task":"tk1","state":"done","summary":"done","at":NOW - 80}),
        turn("t_child", "running", NOW - 30),
    ]);
    assert_ne!(s_orphan.threads["t_child"].pebble_bits & crate::state::PB_NON_BOT_TASK_CHILD, 0);
    let v_orphan = build(&s_orphan, &rows_of(&s_orphan), &Value::Null, &Ctx { hub: "h", now: NOW, query: "", open: &HashSet::new(), selected: "" });
    let run_ids: Vec<&str> = sec(&v_orphan, "running")["rows"].as_array().unwrap().iter().filter_map(|r| r["id"].as_str()).collect();
    assert!(run_ids.contains(&"h|t_child"), "orphaned running child must appear in Running section: {run_ids:?}");

    // Also in "all threads" mode (sidebar.attention = off), the orphaned running child must appear under the project row.
    let mut s_all = s_orphan;
    s_all.apply(&set("sidebar.attention", "off", NOW - 10));
    let v_all = build(&s_all, &rows_of(&s_all), &Value::Null, &Ctx { hub: "h", now: NOW, query: "", open: &HashSet::new(), selected: "" });
    let proj = &sec(&v_all, "active")["rows"][0];
    assert_eq!(proj["running"], 1);
    let proj_thread_ids: Vec<&str> = proj["threads"].as_array().unwrap().iter().filter_map(|r| r["id"].as_str()).collect();
    assert!(proj_thread_ids.contains(&"h|t_child"), "orphaned running child must appear under its project row: {proj_thread_ids:?}");

    // 2. Normal case: running child whose parent is still live (monitoring the active task) stays rolled up under the parent.
    let s_live = st(&[
        pc("p1", "Example", "/w/example", NOW - DAY),
        tc("t_parent", "p1", NOW - 300),
        turn("t_parent", "completed", NOW - 200),
        tc("t_child", "p1", NOW - 60),
        json!({"$":"TaskDelegated","task":"tk2","parent":"t_parent","child":"t_child","depth":1,"at":NOW - 60}),
        turn("t_child", "running", NOW - 30),
    ]);
    let v_live = build(&s_live, &rows_of(&s_live), &Value::Null, &Ctx { hub: "h", now: NOW, query: "", open: &HashSet::new(), selected: "" });
    let live_run_ids: Vec<&str> = sec(&v_live, "running")["rows"].as_array().unwrap().iter().filter_map(|r| r["id"].as_str()).collect();
    assert!(live_run_ids.contains(&"h|t_parent"), "monitoring parent appears in Running: {live_run_ids:?}");
    assert!(!live_run_ids.contains(&"h|t_child"), "running child with live parent stays rolled up under parent: {live_run_ids:?}");
}

#[test]
fn proj_facts_incremental_patch_parity_and_bench() {
    use std::time::Instant;
    let _guard = proj_row_cache_test_lock();
    let now = 2_000_000_000u64;
    let mut st = State::new();
    st.lean = true;
    let mut far1 = State::new();
    far1.lean = true;
    // 112 projects, 15,500 threads; p000 has 5,000 local threads + 40 remote threads (paired with win01).
    for pi in 0..112usize {
        let pid = format!("p{pi:03}");
        st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {pi}"),"root":format!("/home/user/proj-{pi}"),"at":now - 10_000_000 + pi as u64}));
    }
    st.apply(&json!({"$":"SettingSet","key":"project.link.p000","value":"github.com/acme/hot","at":now - 9_000_000}));
    far1.apply(&json!({"$":"ProjectCreated","id":"L1~fp000","title":"Project 0","root":"C:/hot","at":now - 10_000_000}));
    far1.apply(&json!({"$":"SettingSet","key":"project.link.fp000","value":"github.com/acme/hot","at":now - 9_000_000}));
    for rti in 0..40usize {
        let tid = format!("L1~rt_{rti:03}");
        let at = now - 10_000 - (rti as u64) * 500;
        far1.apply(&json!({"$":"ThreadCreated","id":tid,"project":"L1~fp000","title":format!("Remote {rti}"),"at":at}));
        far1.apply(&json!({"$":"TurnChanged","thread":tid,"state": if rti == 0 { "running" } else { "completed" },"at":at}));
    }
    for ti in 0..15_500usize {
        let pid = if ti < 5_000 { "p000".to_string() } else { format!("p{:03}", 1 + (ti % 111)) };
        let tid = format!("t_{ti:05}");
        let at = now - 5_000_000 + (ti as u64) * 300;
        st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {ti}"),"at":at}));
        st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":at}));
    }
    // Several active/running/unread/needs threads in p000
    st.apply(&json!({"$":"TurnChanged","thread":"t_04999","state":"running","at":now - 50}));
    st.apply(&json!({"$":"PendingChanged","thread":"t_04998","count":1,"at":now - 40}));
    st.apply(&json!({"$":"SettingSet","key":"autosettle.output.t_04997","value":"done-summary","at":now - 30}));

    let far = vec![("win01".to_string(), &far1)];
    let init_merged = merged_projects(&st, &far, &|_| false, &|_| String::new(), "desk", &[]);
    let cm = crate::present::merged::CachedMerged::from_merged(&init_merged, &st, &far);
    let open = HashSet::new();

    // Warm ProjFactsCache + ProjRowCache
    set_proj_row_cache_disabled(false);
    clear_proj_row_cache();
    for _ in 0..2 {
        let c = Ctx { hub: "local", now, query: "", open: &open, selected: "t_04996" };
        let (mut r, d) = cm.hydrate_lazy_all(&st, &far);
        let _ = build_and_jump_cached_with_page_lazy_far(&st, &far, &mut r, LazySource { cm: &cm, deferred: &d }, &Value::Null, &c, None, None, None, None);
    }

    let assert_parity = |st: &State, now_t: u64, label: &str| {
        let c = Ctx { hub: "local", now: now_t, query: "", open: &open, selected: "t_04996" };
        // Patched / lazy path
        let (mut r_lazy, d_lazy) = cm.hydrate_lazy_all(st, &far);
        assert!(d_lazy[0].is_some(), "{label}: hot paired p000 should stay deferred in hydrate_lazy_all");
        let (sec_got, jump_got, groups_got, _, _) = build_and_jump_cached_with_page_lazy_far(
            st, &far, &mut r_lazy, LazySource { cm: &cm, deferred: &d_lazy }, &Value::Null, &c, None, None, None, None,
        );
        // Full uncached reference
        set_proj_row_cache_disabled(true);
        let r_ref = cm.hydrate(st, &far);
        let (sec_ref, jump_ref, groups_ref, _, _) = build_and_jump_cached_with_page_deferred_far_arcs(
            st, &far, &r_ref, &Value::Null, &c, None, None, None, None, false,
        );
        let sec_ref_val = Value::Array(sec_ref.into_iter().map(std::sync::Arc::unwrap_or_clone).collect());
        let jump_ref_val = match jump_ref { JumpOut::Ready(v) => v, JumpOut::Pending(p) => p.into_value() };
        set_proj_row_cache_disabled(false);
        assert_eq!(sec_got, sec_ref_val, "{label}: sections mismatch");
        assert_eq!(jump_got, jump_ref_val, "{label}: jump mismatch");
        assert_eq!(groups_got, groups_ref, "{label}: groups mismatch");
    };

    // Exercise a wide sequence of single-thread mutations in hot 5,000-thread paired p000:
    st.apply(&json!({"$":"TurnChanged","thread":"t_04999","state":"completed","at":now + 1}));
    assert_parity(&st, now + 1, "TurnChanged running->completed");

    st.apply(&json!({"$":"TurnChanged","thread":"t_04995","state":"running","at":now + 2}));
    assert_parity(&st, now + 2, "TurnChanged completed->running (leaves r3_jump_cands)");

    st.apply(&json!({"$":"ThreadRenamed","id":"t_04994","title":"Renamed hot thread","at":now + 3}));
    assert_parity(&st, now + 3, "ThreadRenamed");

    st.apply(&json!({"$":"PendingChanged","thread":"t_04998","count":0,"at":now + 4}));
    assert_parity(&st, now + 4, "PendingChanged 1->0");

    st.apply(&json!({"$":"SettingSet","key":"autosettle.read.t_04997","value":"done-summary","at":now + 5}));
    assert_parity(&st, now + 5, "autosettle.read clears unread");

    st.apply(&json!({"$":"ThreadPinned","id":"t_04993","pinned":true,"at":now + 6}));
    assert_parity(&st, now + 6, "ThreadPinned");

    st.apply(&json!({"$":"MessagePosted","thread":"t_04992","msg":"m1","role":"user","text":"bump","at":now + 7}));
    assert_parity(&st, now + 7, "MessagePosted user");

    st.apply(&json!({"$":"TurnChanged","thread":"t_04992","state":"failed","at":now + 8}));
    assert_parity(&st, now + 8, "TurnChanged failed (needs you)");

    st.apply(&json!({"$":"ThreadSettled","id":"t_04992","manual":true,"at":now + 9}));
    assert_parity(&st, now + 9, "ThreadSettled clears failed");

    // Microbenchmark: hot 5,000-thread paired p000 TurnChanged churn
    // BEFORE (simulate pre-fix: eager hydrate of dirty p000 + full Loop 1 rescan of p000) vs AFTER (deferred hydrate + O(1) patch)
    let iters = 30usize;
    let t_before = Instant::now();
    for i in 0..iters {
        let at = now + 100 + i as u64;
        st.apply(&json!({"$":"TurnChanged","thread":"t_04995","state": if i % 2 == 0 { "completed" } else { "running" },"at":at}));
        let c = Ctx { hub: "local", now: at, query: "", open: &open, selected: "t_04996" };
        // Pre-fix: hydrate_project_threads on p000 + ProjFactsCache miss on p000 (other 111 cached)
        set_proj_row_cache_disabled(true);
        let mut r = cm.hydrate_lazy_all(&st, &far).0;
        r[0].threads = cm.hydrate_project_threads(0, &st, &far);
        let _ = build_and_jump_cached_with_page_deferred_far_arcs(&st, &far, &r, &Value::Null, &c, Some(Value::Null), Some(Value::Null), None, None, false);
        set_proj_row_cache_disabled(false);
    }
    let before_ms = t_before.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    clear_proj_row_cache();
    let warm_c = Ctx { hub: "local", now: now + 200, query: "", open: &open, selected: "t_04996" };
    for _ in 0..2 {
        let (mut r, d) = cm.hydrate_lazy_all(&st, &far);
        let _ = build_and_jump_cached_with_page_lazy_far(&st, &far, &mut r, LazySource { cm: &cm, deferred: &d }, &Value::Null, &warm_c, Some(Value::Null), Some(Value::Null), None, None);
    }
    let t_after = Instant::now();
    for i in 0..iters {
        let at = now + 201 + i as u64;
        st.apply(&json!({"$":"TurnChanged","thread":"t_04995","state": if i % 2 == 0 { "completed" } else { "running" },"at":at}));
        let c = Ctx { hub: "local", now: at, query: "", open: &open, selected: "t_04996" };
        let (mut r, d) = cm.hydrate_lazy_all(&st, &far);
        let _ = build_and_jump_cached_with_page_lazy_far(&st, &far, &mut r, LazySource { cm: &cm, deferred: &d }, &Value::Null, &c, Some(Value::Null), Some(Value::Null), None, None);
    }
    let after_ms = t_after.elapsed().as_secs_f64() * 1000.0 / iters as f64;
    eprintln!(
        "BENCH present.unified.hydrate + present.sections (15,500 threads, 112 projs, 5k-thread paired p000, TurnChanged): before={before_ms:.3}ms -> after={after_ms:.3}ms ({:.1}x)",
        before_ms / after_ms.max(0.0001)
    );
    clear_proj_row_cache();
}

#[test]
fn lazy_query_and_task_folders_parity_and_bench() {
    let _guard = proj_row_cache_test_lock();
    use std::time::Instant;
    let now = 1_770_000_000u64;
    let mut st = State::new();
    // Realistic scale: 90 projects, ~9,700 threads (p000 has 4,000 threads + task folders)
    for p in 0..90usize {
        let pid = format!("p{p:03}");
        st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Project {p:03}"),"root":format!("/work/p{p:03}"),"at":1}));
        st.apply(&json!({"$":"SettingSet","key":format!("sidebar.visit.{pid}"),"value":(now - (p as u64) * 3600).to_string(),"at":2}));
        let n_threads = if p == 0 { 4000 } else { 64 };
        for i in 0..n_threads {
            let tid = format!("t_{p:03}_{i:04}");
            let title = if p == 0 && i == 3995 {
                "Power supply schematic review".to_string()
            } else if p == 1 && i == 60 {
                "Power budget calculation".to_string()
            } else if p == 2 && i == 62 {
                "USB-C power delivery".to_string()
            } else {
                format!("Task {p}-{i}")
            };
            let act = now.saturating_sub(((n_threads - i) as u64) * 120);
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":title,"at":act}));
            st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":act + 1}));
            if i < n_threads - 2 {
                st.apply(&json!({"$":"ThreadSettled","id":tid,"at":act + 2}));
            }
        }
    }
    // Add task folders on p000 (the 4,000-thread project) with 4 filed threads
    let far: Vec<(String, &State)> = vec![];
    let p0_key = merged_projects(&st, &far, &|_| false, &|_| String::new(), "desk", &[])
        .into_iter()
        .find(|r| r.here.as_deref() == Some("p000"))
        .unwrap()
        .key
        .to_string();
    st.apply(&json!({"$":"SettingSet","key":"sidebar.folder.def.f1","value":json!({"p":p0_key,"at":100}).to_string(),"at":100}));
    st.apply(&json!({"$":"SettingSet","key":"sidebar.folder.name.f1","value":"Hardware","at":100}));
    for tid in ["t_000_3990", "t_000_3991", "t_000_3992", "t_000_3993"] {
        st.apply(&json!({"$":"SettingSet","key":format!("sidebar.folder.of.{tid}"),"value":"f1","at":101}));
    }
    // One running thread + one needs-you thread
    st.apply(&json!({"$":"TurnChanged","thread":"t_000_3995","state":"running","at":now - 10}));
    st.apply(&json!({"$":"AskOpened","id":"a1","thread":"t_001_0060","kind":"question","tool":"ask","detail":"d","at":now - 5}));

    let init_merged = merged_projects(&st, &far, &|_| false, &|_| String::new(), "desk", &[]);
    let cm = crate::present::merged::CachedMerged::from_merged(&init_merged, &st, &far);
    let open = HashSet::new();

    // Warm ProjFactsCache on empty query
    clear_proj_row_cache();
    {
        let c0 = Ctx { hub: "local", now, query: "", open: &open, selected: "t_000_3995" };
        let (mut r, d) = cm.hydrate_lazy_all(&st, &far);
        let _ = build_and_jump_cached_with_page_lazy_far(&st, &far, &mut r, LazySource { cm: &cm, deferred: &d }, &Value::Null, &c0, Some(Value::Null), Some(Value::Null), None, None);
    }

    // 1. Exact JSON parity across multiple queries + empty query with task folders
    for q in ["", "power", "Project 001", "nonexistent_xyz_query"] {
        let c = Ctx { hub: "local", now, query: q, open: &open, selected: "t_000_3995" };
        set_proj_row_cache_disabled(true);
        let full_rows = cm.hydrate(&st, &far);
        let (sec_oracle, _, _, _, _) = build_and_jump_cached_with_page_deferred_far_arcs(&st, &far, &full_rows, &Value::Null, &c, Some(Value::Null), Some(Value::Null), None, None, false);
        set_proj_row_cache_disabled(false);

        let (mut lazy_rows, def) = cm.hydrate_lazy_all(&st, &far);
        let (sec_lazy, _, _, _, _) = build_and_jump_cached_with_page_lazy_far_deferred_arcs(&st, &far, &mut lazy_rows, LazySource { cm: &cm, deferred: &def }, &Value::Null, &c, Some(Value::Null), Some(Value::Null), None, None, false);
        assert_eq!(
            sections_arcs_to_value(sec_lazy),
            sections_arcs_to_value(sec_oracle),
            "lazy query/folder parity mismatch for query={q:?}"
        );
    }

    // 2. Benchmark: non-empty query before (eager hydrate + no ProjFactsCache) vs after (lazy + ProjFactsCache)
    let iters = 15usize;
    let c_q = Ctx { hub: "local", now, query: "power", open: &open, selected: "t_000_3995" };
    let t_before_q = Instant::now();
    for _ in 0..iters {
        set_proj_row_cache_disabled(true);
        let full_rows = cm.hydrate(&st, &far);
        let _ = std::hint::black_box(build_and_jump_cached_with_page_deferred_far_arcs(&st, &far, &full_rows, &Value::Null, &c_q, Some(Value::Null), Some(Value::Null), None, None, false));
        set_proj_row_cache_disabled(false);
    }
    let before_q_ms = t_before_q.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let t_after_q = Instant::now();
    for _ in 0..iters {
        let (mut lazy_rows, def) = cm.hydrate_lazy_all(&st, &far);
        let _ = std::hint::black_box(build_and_jump_cached_with_page_lazy_far_deferred_arcs(&st, &far, &mut lazy_rows, LazySource { cm: &cm, deferred: &def }, &Value::Null, &c_q, Some(Value::Null), Some(Value::Null), None, None, false));
    }
    let after_q_ms = t_after_q.elapsed().as_secs_f64() * 1000.0 / iters as f64;
    eprintln!(
        "BENCH present.sections query=\"power\" (90 projs, 9,696 threads): before={before_q_ms:.3}ms -> after={after_q_ms:.3}ms ({:.1}x)",
        before_q_ms / after_q_ms.max(0.0001)
    );

    // 3. Benchmark: empty query with task folders on 4,000-thread p000 (cold ProjRowCache)
    let c_empty = Ctx { hub: "local", now, query: "", open: &open, selected: "t_000_3995" };
    let t_before_f = Instant::now();
    for _ in 0..iters {
        set_proj_row_cache_disabled(true);
        let full_rows = cm.hydrate(&st, &far);
        let _ = std::hint::black_box(build_and_jump_cached_with_page_deferred_far_arcs(&st, &far, &full_rows, &Value::Null, &c_empty, Some(Value::Null), Some(Value::Null), None, None, false));
        set_proj_row_cache_disabled(false);
    }
    let before_f_ms = t_before_f.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let t_after_f = Instant::now();
    for _ in 0..iters {
        // Clear ProjRowCache (keeping ProjFactsCache warm!) to measure cold-row render of 4k-thread folder project
        {
            let mut g = proj_row_cache().lock().unwrap_or_else(|e| e.into_inner());
            g.clear();
        }
        let (mut lazy_rows, def) = cm.hydrate_lazy_all(&st, &far);
        let _ = std::hint::black_box(build_and_jump_cached_with_page_lazy_far_deferred_arcs(&st, &far, &mut lazy_rows, LazySource { cm: &cm, deferred: &def }, &Value::Null, &c_empty, Some(Value::Null), Some(Value::Null), None, None, false));
    }
    let after_f_ms = t_after_f.elapsed().as_secs_f64() * 1000.0 / iters as f64;
    eprintln!(
        "BENCH present.sections empty-query with task folders on 4k-thread p000 (cold ProjRowCache): before={before_f_ms:.3}ms -> after={after_f_ms:.3}ms ({:.1}x)",
        before_f_ms / after_f_ms.max(0.0001)
    );
    clear_proj_row_cache();
}






// For a slow-filesystem comparison on Linux, run this test with --nocapture
// under strace -f -e inject=statx:delay_enter=1ms. Gate on work, not wall time.
#[test]
fn large_project_fold_round_trip() {
    use crate::present::{merged::CachedMerged, offdisk};
    use std::time::Duration;
    use std::sync::Arc;
    let _guard = proj_row_cache_test_lock();
    clear_proj_row_cache();
    let mut s = st(&[set("sidebar.attention", "off", NOW)]);
    let dir = crate::plat::tmp::canonical("fold-project");
    let root = dir.to_string_lossy().into_owned();
    for i in 0..2000 { std::fs::write(dir.join(format!("part-{i}.txt")), "x").unwrap(); }
    // A merged name such as desk/p0 differs from the local project id.
    for i in 0..112 {
        let pid = format!("p{i}");
        s.apply(&pc(&pid, &pid, if i == 0 { &root } else { "" }, NOW - 5000));
        if i < 2 { s.apply(&set(&format!("sidebar.pin.desk/{pid}"), "1", NOW)); }
        for j in 0..if i == 0 { 3000 } else { 114 } {
            let id = format!("t{i}_{j}");
            let mut e = tc(&id, &pid, NOW - 4000 + j);
            if i == 0 && j % 10 == 0 {
                let worktree = dir.join(".backplane/worktrees").join(&id);
                std::fs::create_dir_all(&worktree).unwrap();
                e["worktree"] = json!(worktree);
            }
            s.apply(&e);
            if j % 2 == 0 {
                s.apply(&json!({"$":"ThreadSettled","id":id,"manual":true,"at":NOW-500}));
            } else if i == 0 && j < 8 {
                s.apply(&turn(&id, "running", NOW-20));
            }
        }
    }
    let cm = CachedMerged::from_merged(&rows_of(&s), &s, &[]);
    let open = HashSet::from(["proj-done:desk/p0".to_owned()]);
    let c = Ctx { hub: "local", now: NOW, query: "", open: &open, selected: "" };
    let render = |s: &State| {
        let (mut rows, deferred) = cm.hydrate_lazy_all(s, &[]);
        build_and_jump_cached_with_page_lazy_far_deferred_arcs(
            s, &[], &mut rows, LazySource { cm: &cm, deferred: &deferred }, &Value::Null,
            &c, Some(Value::Null), Some(Value::Null), None, None, false,
        ).0
    };
    assert!(cached_project_fold(&s, &cm, "missing", NOW).is_none());
    let active = |sections: &[Arc<Value>]| sections.iter().find(|sec| sec["id"] == "active").unwrap().clone();
    // Same warmed Files view on both paths. The reference re-joins threads,
    // bumps the global revision and reads the directory like a file press.
    let listing = |legacy: bool| {
        let mode = if legacy { offdisk::Mode::Press } else {
            offdisk::for_action("project-fold", || panic!("fold asked for the folder"))
        };
        let d = offdisk::Drawing::start(mode, Arc::new(|| {}));
        let r = dir.to_path_buf();
        let files = offdisk::kept("fold-list", &root, Duration::from_secs(60), move || {
            assert!(legacy, "fold read the directory");
            crate::files::dir::list(&r, "").unwrap()
        }).unwrap();
        assert!(d.missed().is_empty());
        files.len()
    };
    let bytes = listing(true);
    assert!(bytes > 0);
    for legacy in [true, false] {
        let generation = hw_cache_gen();
        drop(render(&s));
        let other = active(&render(&s));
        for folded in [true, false, true, false] {
            let start = std::time::Instant::now();
            let action = if legacy {
                act(&s, &rows_of(&s), "project-fold", "desk/p0", &Value::Null, NOW)
            } else {
                cached_project_fold(&s, &cm, "desk/p0", NOW)
            };
            let (k, v) = action.unwrap().sets.pop().unwrap();
            let action_time = start.elapsed();
            let rev = s.proj_sidebar_global_rev;
            s.apply(&set(&k, &v, NOW));
            if legacy { s.proj_sidebar_global_rev += 1; }
            assert_eq!(listing(legacy), bytes);
            let sections = render(&s);
            eprintln!("legacy={legacy} fold={folded} action={action_time:?} total={:?}", start.elapsed());
            if !legacy {
                assert_eq!(s.proj_sidebar_global_rev, rev);
                // A hardware change from another test legitimately invalidates every section.
                if hw_cache_gen() == generation {
                    assert!(Arc::ptr_eq(&other, &active(&sections)), "unrelated section was rebuilt");
                }
            }
            let p = sections.iter().flat_map(|sec| sec["rows"].as_array().into_iter().flatten()).find(|p| p["nav"] == "desk/p0").unwrap();
            assert_eq!(p["folded"], folded);
            assert_eq!(p["threads"].as_array().unwrap().len(), if folded { 0 } else { PAGE });
            assert_eq!(p["done"].as_array().map_or(0, Vec::len), if folded { 0 } else { PAGE });
        }
    }
}

#[test]
fn renaming_a_thread_to_a_tied_title_preserves_jump_order() {
    let _guard = proj_row_cache_test_lock();
    clear_proj_row_cache();
    let mut s = st(&[pc("p", "Project", "/nowhere/p", NOW - 2), tc("a", "p", NOW - 1), tc("b", "p", NOW - 1)]);
    let cm = crate::present::merged::CachedMerged::from_merged(&rows_of(&s), &s, &[]);
    let open = HashSet::new();
    let c = ctx(&open);
    let draw = |s: &State| {
        let (mut rows, deferred) = cm.hydrate_lazy_all(s, &[]);
        build_and_jump_cached_with_page_lazy(
            s, &mut rows, LazySource { cm: &cm, deferred: &deferred },
            &Value::Null, &c, None, None, None, None,
        ).1
    };
    assert_eq!(draw(&s), jump(&s, &rows_of(&s), &c));
    assert!(s.apply(&json!({"$":"ThreadRenamed","id":"b","title":"T a","at":NOW})));
    assert_eq!(draw(&s), jump(&s, &rows_of(&s), &c));
}

// ---- swarms and rooms under their project -----------------------------------------------------------------------------------------------------
fn room_set(id: &str, name: &str, members: &str) -> Value { json!({"$":"RoomSet","id":id,"name":name,"members":members,"at":NOW - 300}) }
fn swarm_set(id: &str, name: &str, project: &str, members: &str) -> Value { json!({"$":"RoomSet","id":id,"name":name,"kind":"swarm","project":project,"state":"active","members":members,"at":NOW - 300}) }
/// A running swarm (its member `m`) and rooms of every kind: p1's by its threads, p2's by name, and those of no one project.
fn swarm_and_rooms() -> State {
    st(&[pc("p1", "Amp", "/w/amp", NOW - DAY), pc("p2", "Bench", "/w/bench", NOW - DAY), tc("t1", "p1", NOW - 900), tc("t2", "p1", NOW - 900), tc("t3", "p2", NOW - 900), tc("m", "p1", NOW - 400), turn("m", "running", NOW - 60),
        swarm_set("s1", "Placement", "p1", "thread:m"), room_set("r1", "amp-review", "b1\nthread:t1\nthread:t2"), json!({"$":"RoomSet","id":"r2","name":"bench-log","members":"b1","project":"p2","at":NOW - 300}),
        room_set("r3", "bots", "b1\nb2"), room_set("r4", "both", "thread:t1\nthread:t3"), json!({"$":"RoomSet","id":"r5","name":"exchange","members":"thread:t1","ephemeral":true,"at":NOW - 300}), room_set("dm:a:b", "direct", "thread:t1")])
}
fn proj_row(v: &Value, title: &str) -> Value { v.as_array().unwrap().iter().filter(|s| s["kind"] == "projects").flat_map(|s| s["rows"].as_array().cloned().unwrap_or_default()).find(|r| r["title"] == title).unwrap_or(Value::Null) }
fn names(r: &Value, k: &str) -> Vec<String> { r[k].as_array().unwrap_or_else(|| panic!("no {k}: {r}")).iter().map(|x| x["name"].as_str().unwrap().to_string()).collect() }

#[test] fn a_room_belongs_to_the_one_project_of_its_threads_or_the_one_it_names() {
    let mut s = swarm_and_rooms();
    let of = |s: &State, id: &str| s.room_project(&s.rooms_nav[id]).map(str::to_string);
    assert_eq!(of(&s, "r1").as_deref(), Some("p1"), "all its threads are the project's; the bot beside them has none");
    assert_eq!(of(&s, "r2").as_deref(), Some("p2"), "the project it names");
    assert_eq!((of(&s, "r3"), of(&s, "r4")), (None, None), "bots alone, and two projects: no one owner");
    s.apply(&room_set("r6", "far", "thread:t1\nthread:link~t9"));
    assert_eq!(of(&s, "r6"), None, "a member this hub does not know may be another project's");
    // a thread that moves takes the room's owner with it, and the room lists are built again
    let rev = s.rooms_rev;
    s.apply(&json!({"$":"ThreadProjectSet","id":"t2","project":"p2","at":NOW}));
    assert_eq!(of(&s, "r1"), None); assert!(s.rooms_rev > rev);
    s.apply(&json!({"$":"ThreadProjectSet","id":"t1","project":"p2","at":NOW}));
    assert_eq!(of(&s, "r1").as_deref(), Some("p2"));
    // (a thread in no room moves nothing of theirs)
    let rev = s.rooms_rev; s.apply(&json!({"$":"ThreadProjectSet","id":"m","project":"p2","at":NOW})); assert_eq!(s.rooms_rev, rev);
    s.apply(&json!({"$":"ProjectRemoved","id":"p2","at":NOW}));
    assert_eq!((of(&s, "r1"), of(&s, "r2")), (None, None), "a project that is gone lists nothing: its rooms are in the Crew list again");
}
#[test] fn a_projects_swarms_and_rooms_are_under_it_in_both_views_and_fold_with_it() {
    let _guard = proj_row_cache_test_lock();
    let none = HashSet::new();
    for attention in ["on", "off"] {
        let mut s = swarm_and_rooms(); s.apply(&set("sidebar.attention", attention, NOW - 50));
        let v = view_at(&s, &none, NOW); let r = proj_row(&v, "Amp");
        assert_eq!((names(&r, "swarms"), names(&r, "rooms")), (vec!["Placement".to_string()], vec!["amp-review".to_string()]), "{attention}");
        assert_eq!((r["fold"].as_str(), r["folded"].as_bool(), r["running"].as_u64()), (Some("project-fold"), Some(false), Some(2)), "{attention}: the swarm and its member at work");
        assert!(r["under"].as_u64().unwrap() >= 2, "{attention}: both count for its chevron");
        let room = &r["rooms"][0];
        assert_eq!((room["kind"].as_str(), room["nav"].as_str(), room["members"].as_u64(), room["delete"].as_bool()), (Some("room"), Some("@room:r1"), Some(3), Some(true)));
        assert!(room.get("cat").is_none() && room.get("look").is_none(), "cats are bots only");
        // folded: none of its rows, and its row still says what runs
        s.apply(&set(&format!("sidebar.fold.{}", r["nav"].as_str().unwrap()), &NOW.to_string(), NOW));
        let f = proj_row(&view_at(&s, &none, NOW), "Amp");
        assert_eq!((f["folded"].as_bool(), names(&f, "swarms").len(), names(&f, "rooms").len(), f["threads"].as_array().unwrap().len()), (Some(true), 0, 0, 0), "{attention}");
        assert_eq!((f["running"].as_u64(), f["under"].as_u64()), (Some(2), r["under"].as_u64()), "{attention}: the badge stays, and so does what the chevron opens");
        // and one that asks: in Needs you, and said by the folded row
        s.apply(&turn("m", "failed", NOW - 5));
        let v = view_at(&s, &none, NOW); let f = proj_row(&v, "Amp");
        assert_eq!(f["running"].as_u64(), Some(0), "{attention}"); assert!(f["needsCount"].as_u64() >= Some(1), "{attention}: {f}");
        assert_eq!(names(sec(&v, "needs"), "rows"), ["Placement"], "{attention}");
    }
}
#[test] fn a_search_and_the_project_page_find_a_projects_rooms() {
    let _guard = proj_row_cache_test_lock();
    let s = swarm_and_rooms(); let open = HashSet::new();
    let v = build(&s, &rows_of(&s), &Value::Null, &Ctx { hub: "h", now: NOW, query: "review", open: &open, selected: "" });
    assert_eq!((names(&proj_row(&v, "Amp"), "rooms"), proj_row(&v, "Bench")), (vec!["amp-review".to_string()], Value::Null));
    let rows = rows_of(&s); let key = rows.iter().find(|p| p.name == "Bench").unwrap().key.to_string();
    assert_eq!(names(&page(&s, &rows, &key, &Ctx { now: NOW, ..ctx(&open) }, false), "rooms"), ["bench-log"]);
}
/// The row cache sees a room made, renamed, moved and deleted, and a swarm starting and ending, in both views, open and folded: always what a cold build says.
#[test] fn cached_project_rows_follow_their_rooms() {
    let _guard = proj_row_cache_test_lock();
    let far: Vec<(String, &State)> = vec![]; let open = HashSet::new();
    for (attention, folded) in [("on", false), ("on", true), ("off", false), ("off", true)] {
        let mut s = swarm_and_rooms(); s.apply(&set("sidebar.attention", attention, NOW - 50));
        if folded { let key = rows_of(&s).iter().find(|p| p.name == "Amp").unwrap().key.to_string(); s.apply(&set(&format!("sidebar.fold.{key}"), &NOW.to_string(), NOW)); }
        s.rebuild_pebble_index();
        clear_proj_row_cache(); set_proj_row_cache_disabled(false);
        let look = |s: &State, now: u64| {
            let merged = crate::present::merged::merged_projects_in(s, &far, &|_| false, &|_| String::new(), &|_| String::new(), "desk", &[], &|_| String::new(), &|_| String::new());
            let cm = crate::present::merged::CachedMerged::from_merged(&merged, s, &far); let c = Ctx { hub: "h1", now, query: "", open: &open, selected: "" };
            let (mut rows, def) = cm.hydrate_lazy(s, &far);
            let (warm, ..) = build_and_jump_cached_with_page_lazy_far(s, &far, &mut rows, LazySource { cm: &cm, deferred: &def }, &Value::Null, &c, None, None, None, None);
            set_proj_row_cache_disabled(true);
            let (cold, ..) = build_and_jump_cached_with_page(s, &cm.hydrate(s, &far), &Value::Null, &c, None, None, None, None);
            set_proj_row_cache_disabled(false);
            assert_eq!(warm, cold, "{attention} folded={folded} at {now}"); warm
        };
        for _ in 0..3 { look(&s, NOW); }
        let shown = |v: &Value| (names(&proj_row(v, "Amp"), "swarms"), names(&proj_row(v, "Amp"), "rooms"));
        let steps: [(Value, &[&str], &[&str]); 6] = [
            (room_set("r7", "layout", "thread:t1"), &["Placement"], &["amp-review", "layout"]),
            (room_set("r7", "routing", "thread:t1"), &["Placement"], &["amp-review", "routing"]),
            (json!({"$":"ThreadProjectSet","id":"t2","project":"p2","at":NOW + 3}), &["Placement"], &["routing"]),
            (json!({"$":"RoomDeleted","id":"r7","at":NOW + 4}), &["Placement"], &[]),
            (turn("m", "completed", NOW + 5), &["Placement"], &[]),
            (json!({"$":"RoomSet","id":"s1","name":"Placement","members":"thread:m","state":"done","at":NOW + 6}), &[], &[]),
        ];
        for (i, (ev, sw, rm)) in steps.into_iter().enumerate() {
            assert!(s.apply(&ev)); let v = look(&s, NOW + 10 + i as u64);
            let want = |l: &[&str]| if folded { vec![] } else { l.iter().map(|x| x.to_string()).collect::<Vec<_>>() };
            assert_eq!(shown(&v), (want(sw), want(rm)), "{attention} folded={folded} step {i}");
        }
    }
    clear_proj_row_cache();
}

#[test]
fn proj_facts_patch_live_swarm_parity_and_bench() {
    use std::time::Instant;
    let _guard = proj_row_cache_test_lock();
    let now = 2_100_000_000u64;
    let mut st = State::new();
    st.lean = true;
    st.apply(&json!({"$":"ProjectCreated","id":"p000","title":"Hot","root":"/home/user/hot","at":now - 10_000_000}));
    st.apply(&json!({"$":"ProjectCreated","id":"p001","title":"Cold","root":"/home/user/cold","at":now - 10_000_000}));
    for ti in 0..5_000usize {
        let tid = format!("t_{ti:05}");
        let at = now - 5_000_000 + (ti as u64) * 100;
        st.apply(&json!({"$":"ThreadCreated","id":tid,"project":"p000","title":format!("Thread {ti}"),"at":at}));
        st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":at}));
    }
    st.apply(&json!({"$":"TurnChanged","thread":"t_04999","state":"running","at":now - 50}));
    // Live swarm with 4 members in p000
    for si in 0..4usize {
        let sid = format!("swm_{si}");
        st.apply(&json!({"$":"ThreadCreated","id":sid,"project":"p000","title":format!("Swarm {si}"),"at":now - 40 + si as u64}));
        st.apply(&json!({"$":"TurnChanged","thread":sid,"state":"running","at":now - 35 + si as u64}));
    }
    st.apply(&json!({
        "$":"RoomSet","id":"sw_hot","name":"MegaSwarm","kind":"swarm","project":"p000","state":"running",
        "members":"thread:swm_0\nthread:swm_1\nthread:swm_2\nthread:swm_3","at":now - 30
    }));

    let far: Vec<(String, &State)> = vec![];
    let init_merged = merged_projects(&st, &far, &|_| false, &|_| String::new(), "desk", &[]);
    let cm = crate::present::merged::CachedMerged::from_merged(&init_merged, &st, &far);
    let open = HashSet::new();

    set_proj_row_cache_disabled(false);
    clear_proj_row_cache();
    for _ in 0..2 {
        let c = Ctx { hub: "local", now, query: "", open: &open, selected: "t_04998" };
        let (mut r, d) = cm.hydrate_lazy_all(&st, &far);
        let _ = build_and_jump_cached_with_page_lazy_far(&st, &far, &mut r, LazySource { cm: &cm, deferred: &d }, &Value::Null, &c, None, None, None, None);
    }

    let assert_parity = |st: &State, cm: &crate::present::merged::CachedMerged, now_t: u64, expect_deferred: bool, label: &str| {
        let c = Ctx { hub: "local", now: now_t, query: "", open: &open, selected: "t_04998" };
        let (mut r_lazy, d_lazy) = cm.hydrate_lazy_all(st, &far);
        let (sec_got, jump_got, groups_got, _, _) = build_and_jump_cached_with_page_lazy_far(
            st, &far, &mut r_lazy, LazySource { cm, deferred: &d_lazy }, &Value::Null, &c, None, None, None, None,
        );
        if expect_deferred {
            assert!(r_lazy[0].threads.is_empty(), "{label}: p000 must stay deferred (no hydrate_project_threads!)");
        }
        set_proj_row_cache_disabled(true);
        let r_ref = cm.hydrate(st, &far);
        let (sec_ref, jump_ref, groups_ref, _, _) = build_and_jump_cached_with_page_deferred_far_arcs(
            st, &far, &r_ref, &Value::Null, &c, None, None, None, None, false,
        );
        let sec_ref_val = Value::Array(sec_ref.into_iter().map(std::sync::Arc::unwrap_or_clone).collect());
        let jump_ref_val = match jump_ref { JumpOut::Ready(v) => v, JumpOut::Pending(p) => p.into_value() };
        set_proj_row_cache_disabled(false);
        assert_eq!(sec_got, sec_ref_val, "{label}: sections mismatch");
        assert_eq!(jump_got, jump_ref_val, "{label}: jump mismatch");
        assert_eq!(groups_got, groups_ref, "{label}: groups mismatch");
    };

    // 1. Live swarm member MessagePosted (user + assistant), TurnChanged, todos.*, summary.* -> must hit O(1) patch with ZERO hydrate!
    st.apply(&json!({"$":"MessagePosted","thread":"swm_0","msg":"sm1","role":"user","text":"go","at":now + 1}));
    assert_parity(&st, &cm, now + 1, true, "live swarm MessagePosted user");

    st.apply(&json!({"$":"TurnChanged","thread":"swm_1","state":"completed","at":now + 2}));
    assert_parity(&st, &cm, now + 2, true, "live swarm TurnChanged completed");

    st.apply(&json!({"$":"SettingSet","key":"todos.swm_2","value":"[{\"content\":\"x\",\"status\":\"in_progress\"}]","at":now + 3}));
    st.apply(&json!({"$":"SettingSet","key":"summary.swm_2","value":"working","at":now + 4}));
    assert_parity(&st, &cm, now + 4, true, "live swarm todos+summary");

    // 2. Mixed live-swarm + normal thread dirty in same batch -> must still patch without hydrating p000!
    st.apply(&json!({"$":"MessagePosted","thread":"swm_0","msg":"sm2","role":"user","text":"more","at":now + 5}));
    st.apply(&json!({"$":"TurnChanged","thread":"t_04997","state":"running","at":now + 6}));
    assert_parity(&st, &cm, now + 6, true, "mixed live swarm + normal thread");

    // 3. Live swarm member archived -> falls back cleanly with exact parity
    st.apply(&json!({"$":"ThreadArchived","id":"swm_3","archived":true,"at":now + 7}));
    assert_parity(&st, &cm, now + 7, false, "live swarm member archived");

    // 4. Live swarm member deleted -> rebuilds merged + parity
    st.apply(&json!({"$":"ThreadDeleted","id":"swm_3","at":now + 8}));
    let cm2 = crate::present::merged::CachedMerged::from_merged(&merged_projects(&st, &far, &|_| false, &|_| String::new(), "desk", &[]), &st, &far);
    assert_parity(&st, &cm2, now + 8, false, "live swarm member deleted");

    // 5. Swarm ends -> parity
    st.apply(&json!({"$":"RoomSet","id":"sw_hot","name":"MegaSwarm","kind":"swarm","project":"p000","state":"done","members":"thread:swm_0\nthread:swm_1\nthread:swm_2","at":now + 9}));
    assert_parity(&st, &cm2, now + 9, false, "swarm ended");

    // Microbenchmark: live swarm member MessagePosted churn in 5,000-thread p000
    st.apply(&json!({"$":"RoomSet","id":"sw_hot","name":"MegaSwarm","kind":"swarm","project":"p000","state":"running","members":"thread:swm_0\nthread:swm_1\nthread:swm_2","at":now + 20}));
    let cm_b = crate::present::merged::CachedMerged::from_merged(&merged_projects(&st, &far, &|_| false, &|_| String::new(), "desk", &[]), &st, &far);
    let iters = 30usize;
    let t_before = Instant::now();
    for i in 0..iters {
        let at = now + 100 + i as u64;
        st.apply(&json!({"$":"MessagePosted","thread":"swm_0","msg":format!("bm_{i}"),"role":"user","text":"ping","at":at}));
        let c = Ctx { hub: "local", now: at, query: "", open: &open, selected: "t_04998" };
        set_proj_row_cache_disabled(true);
        let mut r = cm_b.hydrate_lazy_all(&st, &far).0;
        r[0].threads = cm_b.hydrate_project_threads(0, &st, &far);
        let _ = std::hint::black_box(build_and_jump_cached_with_page_deferred_far_arcs(&st, &far, &r, &Value::Null, &c, Some(Value::Null), Some(Value::Null), None, None, false));
        set_proj_row_cache_disabled(false);
    }
    let before_ms = t_before.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    clear_proj_row_cache();
    let warm_c = Ctx { hub: "local", now: now + 200, query: "", open: &open, selected: "t_04998" };
    for _ in 0..2 {
        let (mut r, d) = cm_b.hydrate_lazy_all(&st, &far);
        let _ = build_and_jump_cached_with_page_lazy_far(&st, &far, &mut r, LazySource { cm: &cm_b, deferred: &d }, &Value::Null, &warm_c, Some(Value::Null), Some(Value::Null), None, None);
    }
    let t_after = Instant::now();
    for i in 0..iters {
        let at = now + 201 + i as u64;
        st.apply(&json!({"$":"MessagePosted","thread":"swm_0","msg":format!("am_{i}"),"role":"user","text":"ping","at":at}));
        let c = Ctx { hub: "local", now: at, query: "", open: &open, selected: "t_04998" };
        let (mut r, d) = cm_b.hydrate_lazy_all(&st, &far);
        let _ = std::hint::black_box(build_and_jump_cached_with_page_lazy_far(&st, &far, &mut r, LazySource { cm: &cm_b, deferred: &d }, &Value::Null, &c, Some(Value::Null), Some(Value::Null), None, None));
    }
    let after_ms = t_after.elapsed().as_secs_f64() * 1000.0 / iters as f64;
    eprintln!(
        "BENCH present.sections + hydrate live-swarm churn (5k-thread p000): before={before_ms:.3}ms -> after={after_ms:.4}ms ({:.1}x)",
        before_ms / after_ms.max(0.0001)
    );
    clear_proj_row_cache();
}

#[test]
fn deferred_single_pass_query_parity_and_bench() {
    let now = 1_798_534_800u64;
    let mut st = State::new();
    let far: Vec<(String, &State)> = Vec::new();
    // 115 projects × 140 threads ≈ 16,100 threads
    for p in 0..115usize {
        let pid = format!("p_{p:03}");
        let pname = if p == 3 { "Thermal Lab".to_string() } else { format!("Project {p:03}") };
        st.apply(&json!({"$":"ProjectCreated","id":pid,"title":pname,"root":format!("/w/{pid}"),"at":now - 500_000}));
        for j in 0..140usize {
            let tid = format!("t_{p:03}_{j:03}");
            let title = if p == 5 && j == 0 {
                "Parent Root Unmatched".to_string()
            } else if p == 5 && j == 1 {
                "Child Thermal Café Fix".to_string()
            } else if p % 7 == 0 && j % 20 == 0 {
                format!("Thermal Café Check {p}-{j}")
            } else {
                format!("Routine task {p}-{j} on workspace")
            };
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":title,"at":now - ((j as u64) * 60)}));
        }
    }
    // Nest t_005_001 under t_005_000 so we test `is_held` + `selected` parent nesting parity.
    st.apply(&json!({"$":"SettingSet","key":"thread.parent.t_005_001","value":"t_005_000","at":now - 10}));

    let cm = crate::present::merged::CachedMerged::from_merged(
        &merged_projects(&st, &far, &|_| false, &|_| String::new(), "desk", &[]),
        &st,
        &far,
    );
    let open = HashSet::new();

    for (label, query, selected) in [
        ("ascii", "thermal check", ""),
        ("unicode_held_parent", "thermal café", "t_005_001"),
        ("project_name_match", "Thermal Lab", ""),
        ("no_match", "zzzz_no_hit_999", ""),
    ] {
        let c = Ctx { hub: "local", now, query, open: &open, selected };
        // Compare lazy deferred path vs fully-hydrated non-deferred path for 100% JSON parity.
        clear_proj_row_cache();
        let (mut r_lazy, d_lazy) = cm.hydrate_lazy_all(&st, &far);
        let (sec_got, jump_got, _, groups_got, _) = build_and_jump_cached_with_page_lazy_far(
            &st, &far, &mut r_lazy, LazySource { cm: &cm, deferred: &d_lazy }, &Value::Null, &c, Some(Value::Null), Some(Value::Null), None, None,
        );
        clear_proj_row_cache();
        let mut r_full = cm.hydrate_lazy_all(&st, &far).0;
        for pi in 0..r_full.len() {
            r_full[pi].threads = cm.hydrate_project_threads(pi, &st, &far);
        }
        let (sec_ref, jump_ref, _, groups_ref, _) = build_and_jump_cached_with_page_deferred_far_arcs(
            &st, &far, &r_full, &Value::Null, &c, Some(Value::Null), Some(Value::Null), None, None, false,
        );
        let sec_ref_val = Value::Array(sec_ref.into_iter().map(std::sync::Arc::unwrap_or_clone).collect());
        let jump_ref_val = match jump_ref { JumpOut::Ready(v) => v, JumpOut::Pending(p) => p.into_value() };
        assert_eq!(sec_got, sec_ref_val, "sections mismatch for query case {label}");
        assert_eq!(jump_got, jump_ref_val, "jump mismatch for query case {label}");
        assert_eq!(groups_got, groups_ref.map(std::sync::Arc::unwrap_or_clone), "groups mismatch for query case {label}");
    }

    // Direct benchmark: old double-scan (deferred_project_any_word_hit + hydrate_deferred_query_matches)
    // vs new single-pass (QueryMatcher + hydrate_deferred_query_matches_base cached + append_selected_parent_if_held).
    let q = "thermal café";
    let (r_lazy, d_lazy) = cm.hydrate_lazy_all(&st, &far);
    let pre_local = StateFactsPre::of(&st);
    let n_proj = r_lazy.len();
    let df = DeferredFacts {
        deferred: vec![true; n_proj],
        special_ths: (0..n_proj).map(|_| Vec::new()).collect(),
        selected_th: None,
        listed_counts: vec![140; n_proj],
        cached_facts: vec![None; n_proj],
        order_waits: vec![None; n_proj],
        far_valid_untils: vec![u64::MAX; n_proj],
        uber_local: None,
        pre_local,
        lazy: Some(LazySource { cm: &cm, deferred: &d_lazy }),
        far: &far,
    };

    let iters = 10usize;
    let t0 = std::time::Instant::now();
    let mut old_count = 0usize;
    for _ in 0..iters {
        for (pi, p) in r_lazy.iter().enumerate() {
            if deferred_project_any_word_hit(&st, &df, pi, p, q, now) {
                let is_held = p.key == "p_005";
                let got = hydrate_deferred_query_matches(&st, &df, pi, p, q, now, UNDER, is_held, "t_005_001");
                old_count += got.len();
            }
        }
    }
    let before_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let t1 = std::time::Instant::now();
    let mut new_count = 0usize;
    for _ in 0..iters {
        let qm = crate::sidebar::QueryMatcher::new(q);
        let mut cache: crate::state::FastMap<usize, Vec<ThOwned<'_>>> = Default::default();
        for (pi, p) in r_lazy.iter().enumerate() {
            let matched = hydrate_deferred_query_matches_base(&st, &df, pi, p, &qm, now, UNDER);
            if !matched.is_empty() {
                cache.insert(pi, matched);
            }
        }
        for (pi, p) in r_lazy.iter().enumerate() {
            if let Some(mut got) = cache.remove(&pi) {
                let is_held = p.key == "p_005";
                append_selected_parent_if_held(&st, &df, &mut got, is_held, "t_005_001");
                new_count += got.len();
            }
        }
    }
    let after_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;
    assert_eq!(old_count, new_count);
    eprintln!(
        "BENCH present.sections deferred search (115p x 16.1k t): double-scan={before_ms:.3}ms -> single-pass={after_ms:.3}ms ({:.2}x)",
        before_ms / after_ms.max(0.001)
    );
    clear_proj_row_cache();
}
