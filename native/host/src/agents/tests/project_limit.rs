//! A skill or an MCP server limited to one project is not offered in another project's thread, also not in one that was moved away.
use super::*;

#[tokio::test(flavor = "multi_thread")] async fn what_is_limited_to_one_project_is_offered_there_only_and_a_moved_thread_loses_it() {
    let sd = dir("pl-bin"); perf_standin(&sd, 1);
    let (hub, ag, home, work) = start("pl", |w| { let other = w.join("other"); std::fs::create_dir_all(&other).unwrap();
        base_log(w, 1, &format!("{}\n", json!({"$":"ProjectCreated","id":"p2","title":"other","root":other,"at":1700000002}))) }, |_| Cli::standin(&sd)).await;
    // the skill
    let skill = crate::skillx::model::skill_md(&home, "only-here"); std::fs::create_dir_all(skill.parent().unwrap()).unwrap();
    std::fs::write(&skill, "---\nname: only-here\ndescription: zq limited\n---\nbody\n").unwrap();
    let reg = crate::skillx::model::Registry { skills: vec![crate::skillx::model::CustomSkill { id: "only-here".into(), enabled: true, projects: vec!["p1".into()], ..Default::default() }], ..Default::default() };
    std::fs::write(crate::skillx::model::path(&home), serde_json::to_string(&reg).unwrap()).unwrap();
    let sk = crate::skillx::svc::Skillx::new(&hub, &ag, home.join("userhome"));
    // the server
    let m = crate::mcpx::svc::service(&hub, Arc::downgrade(&ag), home.join("userhome"));
    m.change(|l| { l.servers.push(crate::mcpx::model::Server { id: "local".into(), transport: "stdio".into(), command: "true".into(), enabled: true, projects: vec!["p1".into()], ..Default::default() }); Ok(()) }).await.unwrap();
    let offered = || async {
        let (_, guide) = crate::agents::harness_guide::call(&ag, T1, &json!({"topic":"skills"})).await;
        let (_, list) = crate::skillx::tools::list(&sk, T1).await;
        let found = list["discovered"].as_array().unwrap().iter().any(|s| s["name"] == "only-here");
        let (p, project, bot) = m.thread_ctx(T1).await;
        (guide.to_string().contains("only-here"), found, m.for_thread(&p, &project, &bot).len() == 1, m.may(T1, "local", "x").await.get("no").is_none())
    };
    assert_eq!(offered().await, (true, true, true, true), "in its own project");
    hub.commit(&json!({"$":"ThreadProjectSet","id":T1,"project":"p2","at":1700000100})).await.unwrap();
    let end = Instant::now() + Duration::from_secs(10); while ag.world().await.threads.get(T1).unwrap().project != "p2" { assert!(Instant::now() < end); tokio::time::sleep(Duration::from_millis(20)).await }
    assert_eq!(offered().await, (false, false, false, false), "moved to another project: (guide, skill_list, launch, a running turn's next call)");
    // back again, and the server switched off: a running turn's next call hears it in a sentence
    hub.commit(&json!({"$":"ThreadProjectSet","id":T1,"project":"p1","at":1700000101})).await.unwrap();
    while ag.world().await.threads.get(T1).unwrap().project != "p1" { assert!(Instant::now() < end); tokio::time::sleep(Duration::from_millis(20)).await }
    assert_eq!(offered().await, (true, true, true, true));
    m.change(|l| { l.servers[0].enabled = false; Ok(()) }).await.unwrap();
    let no = m.may(T1, "local", "x").await; assert!(no["no"].as_str().unwrap().starts_with("local was turned off"), "{no}");
    ag.shutdown(); drop(work);
}
