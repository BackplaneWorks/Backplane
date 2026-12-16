//! The uberbot's live project context against a real Hub on a temp home: a project's state through the tools and across a restart, the line a
//! finished turn leaves, and the index a turn of the uberbot starts with. Stand-ins only: a turn is events the test commits.
use super::*;
use super::triage::{settle, turn_said, uber};
use crate::agents::mailroom::Mailroom;
use crate::bots::{mail::funnel::Room, projindex::BUDGET, world::World};

fn project(id: &str, title: &str, root: &str) -> Value { json!({"$":"ProjectCreated","id":id,"title":title,"root":root,"at":1}) }
fn thread(id: &str, project: &str, title: &str) -> Value { json!({"$":"ThreadCreated","id":id,"project":project,"title":title,"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":now_s()}) }
fn states(hub: &Arc<Hub>) -> Vec<Value> { log(hub).into_iter().filter(|e| e["$"] == "ProjectStateSet").collect() }
async fn state_of(bots: &Bots, id: &str) -> crate::bots::projstate::ProjectState { bots.world_read().await.project_state.get(id).cloned().unwrap_or_default() }

#[tokio::test] async fn a_projects_state_goes_through_the_tools_and_survives_a_restart() {
    let (hub, bots, _r, _bub, th) = uber("projects-tools").await;
    let home = crate::plat::tmp::dir("projects-tools-roots");
    let r_root = home.join("router"); std::fs::create_dir_all(r_root.join(".backplane")).unwrap();
    std::fs::write(r_root.join(".backplane/intent.md"), "# Goal\nBuild a 4-port router\n").unwrap();
    let r_str = r_root.to_string_lossy().to_string();
    hub.commit_many(&[project("p1", "Router", &r_str), project("p2", "Dock", "/work/dock"), project("p3", "Gone", "/work/gone"), json!({"$":"ProjectRemoved","id":"p3","at":2})]).await.unwrap();
    let plain = json!([{"id":"p1","name":"Router","folder":r_str}, {"id":"p2","name":"Dock","folder":"/work/dock"}]);
    let (ok, rows) = bots.tool_call(&th, "project_list", &json!({})).await;
    assert!(ok);
    assert_eq!(rows[0]["goal"], "Build a 4-port router");
    assert_eq!(rows[0]["running"], 0);
    assert_eq!(rows[0]["state"], "");
    assert_eq!(rows[0]["next"], "");

    let (ok, row) = bots.tool_call(&th, "project_state_set", &json!({"project":"router","disposition":"priority","next_action":"order the rev B boards"})).await;
    assert!(ok, "{row}");
    assert_eq!(row, json!({"id":"p1","name":"Router","folder":r_str,"disposition":"priority","next_action":"order the rev B boards"}), "by name, any case; the answer is the project's row");
    let ev = states(&hub).pop().unwrap();
    assert_eq!((ev["id"].as_str(), ev["by"].as_str().map(|b| b.starts_with("bot:")), ev.get("last_state")), (Some("p1"), Some(true), None), "{ev}");
    for (args, why) in [(json!({"project":"nope","goal":"x"}), "no such project (project_list)"), (json!({"project":"p3","goal":"x"}), "no such project (project_list)"), (json!({"goal":"x"}), "name the project (project_list)"),
        (json!({"project":"p1","disposition":"urgent"}), "disposition is one of: priority, active, snoozed, settled, archived"), (json!({"project":"p1"}), "give at least one of disposition, next_action, goal, last_state")] {
        assert_eq!(bots.tool_call(&th, "project_state_set", &args).await, (false, json!({"error":why})), "{args}");
    }
    assert_eq!(states(&hub).len(), 1, "a refused call logs nothing");
    assert_eq!(bots.tool_call("t-none", "project_state_set", &json!({"project":"p1","goal":"x"})).await, (false, json!({"error":"unknown tool"})), "a bot's tool only");

    // the person's clients and tools: the same change and the same list over the hub's requests (with cached intent.md goal fallback, last_active, and disposition filtering)
    let r = rpc(&hub, "bots.project_state", json!({"project":"p2","disposition":"snoozed","goal":"a dock for the bench"})).await;
    assert_eq!((r["ok"].as_bool(), r["project"]["disposition"].as_str()), (Some(true), Some("snoozed")), "{r}");
    assert_eq!(rpc(&hub, "bots.project_state", json!({"project":"p2","disposition":"x"})).await["ok"], false);
    let want = json!([{"id":"p1","name":"Router","folder":r_str,"disposition":"priority","goal":"Build a 4-port router","next_action":"order the rev B boards","last_active":0},
        {"id":"p2","name":"Dock","folder":"/work/dock","disposition":"snoozed","goal":"a dock for the bench","last_active":0}]);
    let full = bots.tool_call(&th, "project_list", &json!({"all":true})).await;
    assert_eq!(bots.tool_call(&th, "project_list", &json!({"state":true})).await, full);
    assert_eq!(full.1[0]["next_action"], want[0]["next_action"]);
    assert_eq!(full.1[0]["next"], want[0]["next_action"]);
    let (ok, compact) = bots.tool_call(&th, "project_list", &json!({})).await;
    assert!(ok);
    assert_eq!(compact[0]["next"], want[0]["next_action"]);
    assert_eq!(bots.tool_call(&th, "project_list", &json!({"disposition":"priority"})).await, (true, json!([compact[0]])), "disposition filter implies enriched state");
    assert_eq!(bots.tool_call(&th, "project_list", &json!({"disposition":"invalid"})).await, (false, json!({"error":"disposition is one of: priority, active, snoozed, settled, archived"})));
    assert_eq!(rpc(&hub, "bots.projects", json!({})).await["projects"], want);
    assert_eq!(rpc(&hub, "bots.projects", json!({"disposition":"snoozed"})).await["projects"], json!([want[1]]));
    assert_eq!(states(&hub).pop().unwrap()["by"], "person");

    // a restart folds the same state from the log, and a checkpoint from before the field loads with no state and no step by hand
    let mut again = World::default(); again.sync(&hub.store).unwrap();
    assert_eq!(again.project_state, bots.world_read().await.project_state);
    assert_eq!(again.project_state["p1"].disposition(), "priority");
    let mut old = serde_json::to_value(&again).unwrap(); old.as_object_mut().unwrap().remove("project_state").expect("the field is saved");
    let old: World = serde_json::from_value(old).unwrap();
    assert!(old.project_state.is_empty() && old.projects.len() == 3);
    assert_eq!(crate::bots::projindex::list_json(&old, true), plain, "an old hub's projects have no state to list");
}

#[tokio::test] async fn a_finished_turn_leaves_its_line_and_never_what_was_set_by_hand() {
    let (hub, bots, _r, _bub, th) = uber("projects-turn").await;
    hub.commit_many(&[project("p1", "Router", "/work/router"), thread("t1", "p1", "Layout"), thread("t2", "", "No project")]).await.unwrap();
    assert!(bots.tool_call(&th, "project_state_set", &json!({"project":"p1","disposition":"snoozed","next_action":"order the rev B boards"})).await.0);
    turn_said(&hub, "t1", "completed", "```json\n{\"tool\":\"bash\",\"stdout\":\"lots\"}\n```\n\n**Routed** all nets; API_KEY=hunter2 is set\n\nDetails:\n- a\n- b").await;
    settle(&bots).await;
    let s = state_of(&bots, "p1").await;
    assert_eq!(s.last_state, "Layout: Routed all nets; API_KEY=[redacted] is set", "one line: no dump, no secret");
    assert!(s.last_state_at > 0);
    assert_eq!((s.disposition(), s.next_action.as_str()), ("snoozed", "order the rev B boards"), "the turn's note changes nothing a person or bot set");
    let noted = states(&hub).pop().unwrap();
    assert_eq!(noted["by"], "auto"); assert!(noted.get("disposition").is_none() && noted.get("next_action").is_none() && noted.get("goal").is_none(), "{noted}");

    // the same line again is not logged again; a failed turn says so; a thread with no project, and the uberbot's own turn, leave nothing
    let n = states(&hub).len();
    turn_said(&hub, "t1", "completed", "Routed all nets; API_KEY=hunter2 is set").await; settle(&bots).await;
    assert_eq!(states(&hub).len(), n);
    turn_said(&hub, "t2", "completed", "nothing to do with a project").await;
    turn_said(&hub, &th, "completed", "the uberbot spoke").await; settle(&bots).await;
    assert_eq!(states(&hub).len(), n);
    turn_said(&hub, "t1", "failed", "ran out of budget midway").await; settle(&bots).await;
    assert_eq!(state_of(&bots, "p1").await.last_state, "Layout: failed: ran out of budget midway");

    // turns ending while the state is being set: neither loses the other's fields
    let mut jobs = vec![];
    for i in 0..12 {
        let (h, b, t) = (hub.clone(), bots.clone(), th.clone());
        jobs.push(tokio::spawn(async move {
            if i % 2 == 0 { turn_said(&h, "t1", "completed", &format!("finished step {i}")).await }
            else { assert!(b.tool_call(&t, "project_state_set", &json!({"project":"p1","disposition":"priority","next_action":format!("next {i}")})).await.0) }
        }));
    }
    for j in jobs { j.await.unwrap() }
    settle(&bots).await;
    let s = state_of(&bots, "p1").await;
    assert_eq!(s.disposition(), "priority");
    assert!(s.next_action.starts_with("next ") && s.last_state.starts_with("Layout: finished step "), "{s:?}");
    let mut again = World::default(); again.sync(&hub.store).unwrap();
    assert_eq!(again.project_state["p1"], s, "what the lane holds is what the log folds to");
    // an out-of-order / stale auto event committed to the log must not regress last_state or touch manual fields
    let prev = s.clone();
    hub.commit(&json!({"$":"ProjectStateSet","id":"p1","disposition":"archived","next_action":"clobber","last_state":"stale auto","last_state_at":prev.last_state_at.saturating_sub(10),"by":"auto","at":prev.last_state_at.saturating_sub(10)})).await.unwrap();
    assert_eq!(state_of(&bots, "p1").await, prev, "stale auto event leaves state untouched");
}

#[tokio::test] async fn the_uberbots_turn_starts_with_a_bounded_index_of_every_project() {
    let (hub, bots, _r, _bub, th) = uber("projects-index").await;
    let home = crate::plat::tmp::dir("projects-index-roots");
    let root = home.join("router"); std::fs::create_dir_all(root.join(".backplane")).unwrap();
    std::fs::write(root.join(".backplane/intent.md"), "# Goal\n\nA 4-port router for the lab.\n\n# Parts\n- switch chip\n").unwrap();
    let room = Room(Arc::downgrade(&bots));
    assert_eq!(room.turn_block(&th, "hello").await, "", "no project, no memory: nothing is put before the message");

    let mut evs = vec![project("p-router", "Router", &root.to_string_lossy()), thread("t1", "p-router", "Layout")];
    for i in 0..160 {
        let id = format!("p{i:03}");
        evs.push(project(&id, &format!("Project {i:03} with quite a long name to carry"), &home.join(format!("missing-{i}")).to_string_lossy()));
        let d = ["", "active", "snoozed", "settled", "archived"][i % 5];
        let mut set = json!({"$":"ProjectStateSet","id":id,"next_action":format!("next step {i} {}", "and more ".repeat(40)),"last_state":"state ".repeat(60),"by":"person","at":now_s() - 86_400});
        if !d.is_empty() { set["disposition"] = json!(d) }
        evs.push(set);
    }
    evs.push(json!({"$":"ProjectStateSet","id":"p-router","disposition":"priority","next_action":"order rev B","by":"person","at":now_s()}));
    hub.commit_many(&evs).await.unwrap();
    turn_said(&hub, "t1", "completed", "Routed the DDR lanes").await; settle(&bots).await;

    let block = room.turn_block(&th, "hello").await;
    assert!(block.starts_with("<projects count=\"161\">\n") && block.ends_with("\n</projects>"), "{block}");
    assert!(block.chars().count() <= BUDGET, "{} characters for 161 projects", block.chars().count());
    let lines: Vec<&str> = block.lines().collect();
    assert!(lines[3].starts_with("Router [p-router] | priority | now | goal: A 4-port router for the lab. | state: Layout: Routed the DDR lanes | next: order rev B"), "the priority project leads with [id] and intent file goal: {}", lines[3]);
    assert!(lines[4].contains(" | active | "), "{}", lines[4]);
    for label in ["not shown in detail, by recency (", "snoozed (32)", "settled (32)", "archived (32)"] { assert!(block.contains(label), "{label}\n{block}") }
    assert_eq!(room.turn_block(&th, "hello").await, block, "the same state gives the same block");
    assert_eq!(bots.intents.reads.load(std::sync::atomic::Ordering::SeqCst), 1, "one intent file exists and it was read once: the 160 missing ones cost a stat, and a second turn none");
    // the block is Backplane's, not the person's words, and a memory comes before it
    assert_eq!(crate::agents::skills::own_words(&format!("{block}\n\nuse $pcb")), "\n\nuse $pcb");
    hub.commit(&json!({"$":"MemorySaved","bot":_bub,"key":"user.tea","kind":"user","text":"likes tea","tags":"","at":now_s()})).await.unwrap();
    let both = room.turn_block(&th, "hello").await;
    assert!(both.starts_with("<memory>\n") && both.ends_with(&format!("</memory>\n\n{block}")), "{both}");

    // the uberbot's private back-office lane also receives <projects>, and its prompt documents <projects> + project_state_set
    let priv_th = format!("mailcoord-{_bub}-1");
    hub.commit_many(&[
        json!({"$":"SettingSet","key":format!("mail.private.owner.{priv_th}"),"value":_bub,"at":now_s()}),
        json!({"$":"RunSet","thread":priv_th,"bot":_bub,"conv":"c-priv","mail":"m-priv","at":now_s()}),
    ]).await.unwrap();
    let priv_block = room.turn_block(&priv_th, "hello").await;
    assert!(priv_block.contains("<projects count=\"161\">\n") && priv_block.contains("Router [p-router] | priority | "), "{priv_block}");
    let u_std = bots.bot_prompt(&th).await;
    let u_frt = bots.bot_prompt_for_tier(&th, crate::agents::tier::ModelTier::Frontier).await;
    assert!(u_std.contains("<projects>") && u_std.contains("project_state_set"), "{u_std}");
    assert!(u_frt.contains("<projects>") && u_frt.contains("project_state_set"), "{u_frt}");

    // another bot's turn has its memory and no index
    let ada = bot(&hub, "ada").await;
    let ada_th = bots.world_read().await.bot(&ada).unwrap().thread.clone();
    assert!(!room.turn_block(&ada_th, "hello").await.contains("<projects"));
}

#[tokio::test]
async fn memory_tools_keep_metadata_warn_without_refusing_and_archive_only_notes(){
    let (hub,bots,_r,bub,th)=uber("memory-tools").await;
    let now=now_s();
    let args=json!({"kind":"pref","key":"pref.ui.render.default","text":"Keep the UI square","scope":"global","pinned":true});
    assert!(bots.tool_call_at(&th,"memory_save",&args,now).await.0);
    let (ok,warning)=bots.tool_call_at(&th,"memory_save",&json!({"kind":"pref","key":"pref.ui.render.default.layout","text":"x".repeat(401)}),now).await;
    assert!(ok && warning["note"].as_str().unwrap().contains("400") && warning["note"].as_str().unwrap().contains("pref.ui.render.default."));
    let (_,update)=bots.tool_call_at(&th,"memory_save",&json!({"kind":"pref","key":"pref.ui.render.default","text":"Prefer square UI panels"}),now).await;
    assert!(!update["note"].as_str().unwrap().contains("Similar"));
    let (_,prefs)=bots.tool_call_at(&th,"memory_recall",&json!({"query":"panels"}),now).await;
    assert_eq!((prefs[0]["pinned"].as_bool(),prefs[0]["scope"].as_str()),(Some(true),Some("global")));
    let old=now-30*86400-1;
    for kind in ["note","fact"]{
        assert!(bots.tool_call_at(&th,"memory_save",&json!({"kind":kind,"key":format!("{kind}.router"),"text":"RF pipeline"}),old).await.0);
    }
    let (_,list)=bots.tool_call_at(&th,"memory_list",&json!({"kind":"note"}),now).await;
    assert_eq!(list,json!([]));
    for (archive,n) in [(false,1),(true,2)]{
        let (_,hits)=bots.tool_call_at(&th,"memory_recall",&json!({"query":"RF","include_archived":archive}),now).await;
        assert_eq!(hits.as_array().unwrap().len(),n);
    }
    let mut w=World::default(); w.sync(&hub.store).unwrap();
    assert!(w.mems[&crate::bots::world::mem_at(&bub,"pref.ui.render.default")].pinned);
    assert_eq!(w.mems.len(),4);
}

#[tokio::test]
async fn triage_changes_only_the_dynamic_turn_and_project_scope_follows_the_thread(){
    let (hub,bots,_r,bub,th)=uber("memory-prefix").await;
    let room=Room(Arc::downgrade(&bots));
    let now=now_s();
    let mut events:Vec<_>=(0..24).map(|i|project(&format!("p{i}"),&format!("Example {i}"),"")).collect();
    events.extend([thread("build","p23","Build"),
        json!({"$":"TurnChanged","thread":"build","state":"running","at":now}),
        json!({"$":"MemorySaved","bot":bub,"kind":"fact","key":"fact.special","scope":"project:p23","text":"Feature board","at":now})]);
    hub.commit_many(&events).await.unwrap();
    let (_,compact)=bots.tool_call(&th,"project_list",&json!({})).await;
    let (_,full)=bots.tool_call(&th,"project_list",&json!({"all":true})).await;
    assert_eq!(compact.as_array().unwrap().len(),20);
    assert_eq!(compact[0]["running"],1);
    assert_eq!(compact[0]["last_active"],now);
    assert_eq!(full.as_array().unwrap().len(),24);
    let system=bots.bot_prompt(&th).await;
    assert!(!room.turn_block(&th,"something else").await.contains("fact.special"));
    let first=room.turn_block(&th,"Example 23").await;
    assert!(first.contains("fact.special"));
    hub.commit(&json!({"$":"SettingSet","key":format!("triage.audit.{bub}.1"),"value":"new evidence","at":now})).await.unwrap();
    assert_eq!(system,bots.bot_prompt(&th).await);
    let second=room.turn_block(&th,"Example 23").await;
    assert!(second.starts_with(&first) && second.contains("<recent_private_triage_assessments>") && second.contains("new evidence"));
    assert!(!crate::agents::skills::own_words(&second).contains("new evidence"));
}
