use super::*;
const NOW: u64 = 1_900_000_000;
fn set(k: &str, v: &str) -> Value { json!({"$":"SettingSet","key":k,"value":v,"at":NOW}) }
fn tc(id: &str, project: &str, title: &str, at: u64) -> Value { json!({"$":"ThreadCreated","id":id,"project":project,"title":title,"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":at}) }
fn turn(id: &str, state: &str, at: u64) -> Value { json!({"$":"TurnChanged","thread":id,"state":state,"at":at}) }
fn bot(id: &str, name: &str) -> Value { json!({"$":"BotSet","id":id,"name":name,"thread":format!("chat-{id}"),"look":3,"color":"","auto":false,"persona":"","about":"","by":"","at":NOW - 900}) }
fn world(more: &[Value]) -> State {
    let mut s = State::new(); s.lean = true;
    let base = [json!({"$":"ProjectCreated","id":"p1","title":"Bench","root":"/nowhere/bench","at":NOW - 999}), bot("b1", "Bub"), bot("b2", "Ada"), set("uber.bot", "b1"),
        tc("t-proj", "p1", "Route the board", NOW - 80)];
    for e in base.iter().chain(more) { s.apply(e); }
    s
}
fn ctx<'a>(open: &'a HashSet<String>, query: &'a str) -> Ctx<'a> { Ctx { hub: "h", now: NOW, query, open, selected: "" } }
fn of(s: &State, bot: &str) -> Value { let o = HashSet::new(); work(s, s, &ctx(&o, ""), bot, if bot == "b1" { "Bub" } else { "Ada" }, &Value::Null) }
fn titles(v: &Value) -> Vec<&str> { v["rows"].as_array().into_iter().flatten().map(|r| r["title"].as_str().unwrap()).collect() }

#[test] fn a_bots_own_threads_are_under_it_and_no_one_elses() {
    let s = world(&[tc("t1", "bot:b1", "Find 3 Airbnbs in Lisbon", NOW - 50), tc("t2", "bot:b2", "Watch the queue", NOW - 40)]);
    assert_eq!((titles(&of(&s, "b1")), titles(&of(&s, "b2"))), (vec!["Find 3 Airbnbs in Lisbon"], vec!["Watch the queue"]));
    assert!(of(&world(&[]), "b1").is_null(), "a bot with none has no fold and no rows");
    let r = &of(&s, "b1")["rows"][0];
    assert_eq!((r["id"].as_str(), r["project"].as_str(), r["owned"].as_bool()), (Some("h|t1"), Some("Bub"), Some(true)));
    // cats are the bots': a thread's row carries nothing to draw one by (pref.cats-bots-only)
    for k in ["look", "cat", "color", "mood"] { assert!(r.get(k).is_none(), "{k}: {r}") }
}
#[test] fn what_asks_leads_then_what_works_then_an_unseen_stop_then_the_newest() {
    let s = world(&[tc("old", "bot:b1", "old", NOW - 900), turn("old", "completed", NOW - 800), tc("new", "bot:b1", "new", NOW - 300), turn("new", "completed", NOW - 200),
        tc("bad", "bot:b1", "bad", NOW - 700), turn("bad", "failed", NOW - 600), tc("run", "bot:b1", "run", NOW - 500), turn("run", "running", NOW - 500),
        tc("ask", "bot:b1", "ask", NOW - 990), json!({"$":"PendingChanged","thread":"ask","count":1,"at":NOW - 980})]);
    let w = of(&s, "b1");
    assert_eq!(titles(&w), ["ask", "run", "bad", "new", "old"]);
    assert_eq!((w["needs"].as_u64(), w["running"].as_u64(), w["more"].as_u64()), (Some(1), Some(1), Some(0)));
}
#[test] fn a_folded_bot_counts_what_failed_until_it_is_looked_at() {
    let evs = [tc("bad", "bot:b1", "bad", NOW - 700), turn("bad", "failed", NOW - 600), tc("cut", "bot:b1", "cut", NOW - 700), turn("cut", "interrupted", NOW - 600), set("sidebar.fold.bot:b1", &NOW.to_string())];
    let mut s = world(&evs); let w = of(&s, "b1");
    assert_eq!((w["folded"].as_bool(), w["failed"].as_u64(), w["needs"].as_u64(), w["running"].as_u64()), (Some(true), Some(1), Some(0), Some(0)));
    s.apply(&set("sidebar.looked.bad", &NOW.to_string())); assert_eq!(of(&s, "b1")["failed"], 0, "looked at");
}
#[test] fn what_was_put_away_is_not_listed_until_it_asks() {
    let away = [tc("a", "bot:b1", "archived", NOW - 50), json!({"$":"ThreadArchived","id":"a","archived":true,"at":NOW - 40}), tc("s", "bot:b1", "settled", NOW - 50), json!({"$":"ThreadSettled","id":"s","manual":true,"at":NOW - 40}),
        tc("d", "bot:b1", "deleted", NOW - 50), json!({"$":"ThreadDeleted","id":"d","at":NOW - 40})];
    assert!(of(&world(&away), "b1").is_null());
    let mut asks = away.to_vec(); asks.push(json!({"$":"PendingChanged","thread":"s","count":1,"at":NOW - 30}));
    assert_eq!(titles(&of(&world(&asks), "b1")), ["settled"]);
}
#[test] fn a_thread_that_one_of_them_launched_is_its_launchers() {
    let kid = [tc("lead", "bot:b1", "lead", NOW - 50), tc("kid", "bot:b1", "kid", NOW - 40), json!({"$":"ThreadParentSet","id":"kid","parent":"lead","at":NOW - 40})];
    assert_eq!(titles(&of(&world(&kid), "b1")), ["lead"]);
}
#[test] fn a_long_list_shows_a_few_and_says_how_many_more_and_a_search_finds_the_rest() {
    let evs: Vec<Value> = (0..9).flat_map(|i| [tc(&format!("t{i}"), "bot:b1", &format!("errand {i}"), NOW - 100 - i), turn(&format!("t{i}"), "completed", NOW - 90 - i)]).collect();
    let s = world(&evs); let w = of(&s, "b1");
    assert_eq!((w["few"].as_u64(), w["more"].as_u64(), w["all"].as_bool()), (Some(5), Some(4), Some(false)));
    let mut shut = world(&evs); shut.apply(&set("sidebar.fold.bot:b1", &NOW.to_string()));
    assert_eq!(of(&shut, "b1")["more"], 0, "folded away, nothing hangs under the bot");
    let open: HashSet<String> = [all_key("b1")].into(); assert_eq!(work(&s, &s, &ctx(&open, ""), "b1", "Bub", &Value::Null)["all"], true);
    let none = HashSet::new(); assert_eq!(titles(&work(&s, &s, &ctx(&none, "errand 7"), "b1", "Bub", &Value::Null)), ["errand 7"]);
}
#[test] fn the_fold_is_the_projects_fold_kept_in_the_hub() {
    let mut s = world(&[tc("t1", "bot:b1", "x", NOW - 50), turn("t1", "running", NOW - 50)]);
    let act = |s: &State| super::super::sections::act(s, &[], "project-fold", "bot:b1", &Value::Null, NOW).unwrap().sets;
    let sets = act(&s); assert_eq!(sets, [("sidebar.fold.bot:b1".to_string(), NOW.to_string())]);
    s.apply(&set(&sets[0].0, &sets[0].1));
    let w = of(&s, "b1"); assert_eq!((w["folded"].as_bool(), titles(&w).len(), w["running"].as_u64()), (Some(true), 0, Some(1)), "folded, it still counts what works");
    assert_eq!(act(&s)[0].1, "", "the same press opens it");
    assert!(super::super::sections::act(&s, &[], "project-fold", "nothing", &Value::Null, NOW).is_none());
}
#[test] fn a_running_errand_is_in_running_named_by_its_bot_and_an_ask_in_needs_you() {
    let s = world(&[tc("t1", "bot:b1", "Find flights", NOW - 50), turn("t1", "running", NOW - 50), tc("t2", "bot:b1", "Book the table", NOW - 60), json!({"$":"PendingChanged","thread":"t2","count":1,"at":NOW - 40})]);
    let open = HashSet::new(); let v = sections::build(&s, &[], &Value::Null, &ctx(&open, ""));
    let row = |id: &str| v.as_array().unwrap().iter().find(|x| x["id"] == id).map(|x| x["rows"][0].clone()).unwrap_or_else(|| panic!("no {id}: {v}"));
    assert_eq!((row("running")["title"].as_str(), row("running")["project"].as_str()), (Some("Find flights"), Some("Bub")));
    assert_eq!((row("needs")["title"].as_str(), row("needs")["project"].as_str()), (Some("Book the table"), Some("Bub")));
}
