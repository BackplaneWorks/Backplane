//! The uberbot's live project context against a real Hub on a temp home: a project's state through the tools and across a restart, the line a
//! finished turn leaves, and the index a turn of the uberbot starts with. Stand-ins only: a turn is events the test commits.
use super::*;
use super::triage::uber;
use crate::bots::world::World;

fn project(id: &str, title: &str, root: &str) -> Value { json!({"$":"ProjectCreated","id":id,"title":title,"root":root,"at":1}) }
fn states(hub: &Arc<Hub>) -> Vec<Value> { log(hub).into_iter().filter(|e| e["$"] == "ProjectStateSet").collect() }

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

