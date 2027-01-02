//! A file link opens inside Backplane: its project's thread, the tab that draws it, the file loaded; never the system's app for a design file.
use super::*;

fn st() -> State {
    let mut s = State::new(); s.lean = true;
    for e in [json!({"$":"ProjectCreated","id":"pa","title":"Amp","root":"/w/amp","at":1}),
              json!({"$":"ProjectCreated","id":"pk","title":"Kit","root":"/w/amp/kit","at":1}),
              json!({"$":"ProjectCreated","id":"pe","title":"Empty","root":"/w/empty","at":1}),
              json!({"$":"ThreadCreated","id":"ta","project":"pa","title":"A","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":5}),
              json!({"$":"ThreadCreated","id":"tb","project":"pa","title":"B","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":9}),
              json!({"$":"ThreadCreated","id":"tk","project":"pk","title":"K","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":3})] { assert!(s.apply(&e)); }
    s
}
fn files(p: &str) -> bool { matches!(p, "/w/amp/boards/main/main.kicad_pcb" | "/w/amp/boards/main/main.kicad_sch" | "/x/loose.kicad_pcb") }
fn plan_of(sel: &str, href: &str) -> Plan { plan(&st(), sel, href, "/home/me", &files) }
fn open(thread: &str, pid: &str, action: &'static str, value: &str) -> Plan { Plan::Open { thread: thread.into(), open: vec![(format!("project-closed:{pid}"), false)], action, value: value.into() } }

#[test] fn a_file_opens_in_its_projects_thread_on_the_tab_that_draws_it() {
    // the thread on show is the project's: it stays
    assert_eq!(plan_of("ta", "boards/main/main.kicad_pcb"), open("ta", "pa", "fm-open", "boards/main/main.kicad_pcb"));
    assert_eq!(plan_of("ta", "/w/amp/boards/main/main.kicad_sch"), open("ta", "pa", "fm-open", "boards/main/main.kicad_sch"));
    // another project's thread on show: the file's project, at its newest thread
    assert_eq!(plan_of("tk", "file:///w/amp/boards/main/main.kicad_pcb"), open("tb", "pa", "fm-open", "boards/main/main.kicad_pcb"));
    // the deepest project folder holds it
    assert_eq!(plan_of("ta", "/w/amp/kit/k.kicad_sch"), open("tk", "pk", "fm-open", "k.kicad_sch"));
    // a model on Mech (by its path), a KiCad project on its board, a Gerber drawn itself on the Board page, a note on Files
    assert_eq!(plan_of("ta", "/w/amp/mech/case.step"), open("ta", "pa", "view", "mech\t/w/amp/mech/case.step"));
    assert_eq!(plan_of("tk", "/w/amp/boards/main/main.kicad_pro"), open("tb", "pa", "fm-open", "boards/main/main.kicad_pcb"));
    assert_eq!(plan_of("ta", "/w/amp/mfg/gerbers/main-F_Cu.gbr"), open("ta", "pa", "fm-open", "mfg/gerbers/main-F_Cu.gbr"));
    assert_eq!(plan_of("ta", "/w/amp/README.md"), open("ta", "pa", "fm-open", "README.md"));
    // source opens in the Files tab's editor (fm::code_text); a file the viewer does not draw, in a project: the system's, as before
    assert_eq!(plan_of("ta", "/w/amp/src/main.rs"), open("ta", "pa", "fm-open", "src/main.rs"));
    assert_eq!(plan_of("ta", "/w/amp/fw/app.bin"), Plan::Os("/w/amp/fw/app.bin".into()));
}

#[test] fn allowed_normalizes_windows_paths_and_preserves_posix_case() {
    assert_eq!(allowed_key(r"C:\Dev\Fixtures\Jig_v5.STEP"), "c:/dev/fixtures/jig_v5.step");
    assert_eq!(allowed_key(r"\\?\C:\Dev\Fixtures\Jig_v5.step"), "c:/dev/fixtures/jig_v5.step");
    assert_eq!(allowed_key(r"\\?\UNC\Server\Share\CAD\Part.step"), "//server/share/cad/part.step");
    assert_eq!(allowed_key("/home/User/CAD/Part.step"), "/home/User/CAD/Part.step");

    let win_fwd = "C:/Work/Fixtures/pogo_jig_test_norm.step";
    let win_back = r"c:\work\fixtures\Pogo_Jig_Test_Norm.STEP";
    let win_ext = r"\\?\C:\Work\Fixtures\pogo_jig_test_norm.step";
    allow(win_fwd);
    assert!(allowed(win_fwd), "exact match");
    assert!(allowed(win_back), "Windows backslash and case variant must match");
    assert!(allowed(win_ext), "Windows \\\\?\\ extended path must match");

    let posix_a = "/tmp/bp-filelink-test/CaseA.step";
    let posix_b = "/tmp/bp-filelink-test/casea.step";
    allow(posix_a);
    assert!(allowed(posix_a));
    assert!(!allowed(posix_b), "POSIX paths stay case-sensitive");
}

#[cfg(unix)]
#[test] fn a_short_project_link_can_resolve_to_a_longer_unicode_path() {
    let dir = crate::plat::tmp::canonical("project-link");
    let root = dir.join("root");
    let folder = "🚀".repeat(48);
    std::fs::create_dir_all(root.join(&folder)).unwrap();
    let target = root.join(&folder).join("板.kicad_pro");
    std::fs::write(&target, "").unwrap();
    let link = dir.join("a.kicad_pro");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let mut s = st();
    s.apply(&json!({"$":"ProjectCreated","id":"pl","title":"Link","root":root.to_string_lossy(),"at":10}));
    s.apply(&json!({"$":"ThreadCreated","id":"tl","project":"pl","title":"Link","at":11}));
    let pcb = target.with_extension("kicad_pcb");
    assert_eq!(plan(&s, "tl", link.to_str().unwrap(), "", &|f| f == pcb.to_str().unwrap()),
        open("tl", "pl", "fm-open", &format!("{folder}/板.kicad_pcb")));
}

#[test]
fn file_urls_are_local_to_the_owner() {
    let resolve = |s| absolute(s, "/project", "/home/user");
    assert_eq!(resolve("file://LOCALHOST/a%20b.rs#L7-L12").as_deref(), Some("/a b.rs"));
    for s in ["file://server/a", "file://localhost.evil/a", "file:////server/a",
              "file:///%5Cserver/a", "file:///%0Da", "file:///%00a", "file://remote/a#L3"] {
        assert_eq!(resolve(s), None, "{s}");
    }
    for s in ["file:///C:/a%20b.rs#L7-L12", r"C:\a b.rs:7", "C:/a b.rs"] {
        assert_eq!(resolve(s).as_deref(), cfg!(windows).then_some("C:/a b.rs"), "{s}");
    }
}

#[test]
fn remote_links_use_the_owners_separators_and_folder_boundary() {
    let root = r"C:\Work\Board";
    for s in [r"c:\work\board\out\a.png", "file:///C:/Work/Board/out/a.png#L2", "out/a.png"] {
        assert_eq!(peer_relative(root, s).as_deref(), Some("out/a.png"), "{s}");
    }
    for s in ["file:///C:/Work/Board/%2e%2e/x", "C:/Work/Board2/x", "../x", "file://server/x", "out/NUL.txt"] {
        assert_eq!(peer_relative(root, s), None, "{s}");
    }
    assert_eq!(peer_relative("/Users/user/P", "/Users/user/p/a.png"), None);
    assert_eq!(peer_relative("/Users/user/P", "/Users/user/P/a.png").as_deref(), Some("a.png"));
}

/// A document a bot links from its own folder: on Files in the bot's chat, which reads through the hub. Nothing private, and only in that chat.
#[test]
fn a_bots_own_document_opens_in_its_chat() {
    let mut st = State::new();
    for e in [json!({"$":"ThreadCreated","id":"tb","project":"","title":"Scout","env":"local","branch":"","worktree":"/home/user/.backplane/bots/b1","provider":"claude","model":"","at":1}),
        json!({"$":"ThreadCreated","id":"tc","project":"","title":"Other","env":"local","branch":"","worktree":"/home/user/.backplane/bots/b2","provider":"claude","model":"","at":1}),
        json!({"$":"BotSet","id":"b1","name":"Scout","thread":"tb","at":2}), json!({"$":"BotSet","id":"b2","name":"Other","thread":"tc","at":2})] { assert!(st.apply(&e)); }
    let click = |sel: &str, f: &str| plan(&st, sel, &format!("/home/user/.backplane/bots/b1/{f}"), "/home/user", &|_| true);
    assert_eq!(click("tb", "trip/people.md:3"), Plan::Open { thread: "tb".into(), open: vec![], action: "fm-open", value: "trip/people.md".into() });
    for (sel, f) in [("tc", "trip/people.md"), ("tb", "memory/people.md"), ("tb", "token.txt"), ("tb", "trip/plan.docx"), ("tb", "../b2/trip/theirs.md")] {
        assert!(matches!(click(sel, f), Plan::Os(_)), "{sel} {f}");
    }
}
