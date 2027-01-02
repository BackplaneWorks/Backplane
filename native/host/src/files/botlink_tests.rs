use super::*;
use crate::{auth::Req, hub::{Cfg, TestHub}, presenter::Canned};
use serde_json::{json, Value};

const DOC: &str = "# People to meet\n\n- Alex\n";

/// A hub with the bots b1 (chat tb) and b2 (chat tc), a project thread t1, and b1's folder full of files.
struct Up { hub: TestHub, _bots: Arc<crate::bots::Bots>, dir: PathBuf }
async fn up(tag: &str) -> Up {
    let tmp = crate::plat::tmp::canonical(&format!("botlink-{tag}"));
    let (home, proj) = (tmp.join("hub"), tmp.join("proj"));
    std::fs::create_dir_all(&home).unwrap(); std::fs::create_dir_all(&proj).unwrap();
    std::fs::write(home.join("token"), "tok").unwrap();
    let root = crate::bots::relocate::root(&home);
    let thread = |id: &str, project: &str, worktree: &Path| json!({"$":"ThreadCreated","id":id,"project":project,"title":id,"env":"local","branch":"","worktree":worktree,"provider":"claude","model":"","at":2});
    let log = [json!({"$":"ProjectCreated","id":"p1","title":"P","root":proj,"at":1}), thread("t1", "p1", Path::new("")),
        thread("tb", "", &root.join("b1")), thread("tc", "", &root.join("b2")),
        json!({"$":"BotSet","id":"b1","name":"Scout","thread":"tb","at":3}), json!({"$":"BotSet","id":"b2","name":"Other","thread":"tc","at":3})];
    std::fs::write(home.join("events.jsonl"), log.iter().map(|e| format!("{e}\n")).collect::<String>()).unwrap();
    let cfg = Cfg { home, version: "0.14.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() };
    let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let bots = crate::bots::start_recording(hub.clone()).await;
    share::refresh(&hub).await;
    for id in ["b1", "b2"] { for d in ["trip", "memory", "runs", "config"] { std::fs::create_dir_all(root.join(id).join(d)).unwrap() } }
    std::fs::write(root.join("b1/trip/people.md"), DOC).unwrap();
    Up { hub: TestHub::new(hub, tmp), _bots: bots, dir: root.join("b1") }
}
impl Up {
    fn at(&self, rel: &str) -> String { self.dir.join(rel).to_string_lossy().into_owned() }
    async fn say(&self, thread: &str, id: &str, role: &str, text: &str) {
        self.hub.commit(&json!({"$":"MessagePosted","thread":thread,"msg":id,"role":role,"text":text,"at":1700000000})).await.unwrap();
    }
    async fn resolve(&self, thread: &str, url: &str, browser: bool) -> Value {
        crate::data::link::resolve_for(&self.hub, &json!({"thread":thread,"url":url}), browser).await.unwrap()
    }
    async fn get(&self, who: Who, url: &str) -> String {
        let (req, mut out) = (Req::new("GET", url, vec![]), Vec::new());
        if req.route() == "/file" { share::serve_file(&self.hub, &mut out, who, &req).await.unwrap() } else { share::serve_files_get(&self.hub, &mut out, who, &req).await.unwrap() }
        String::from_utf8_lossy(&out).into_owned()
    }
    async fn piece(&self, thread: &str, path: &str) -> bool {
        let p = json!({"thread":thread,"path":path});
        let (v, body) = share::serve_blob_piece(&self.hub, &p).await;
        assert_eq!(v["error"].is_null() && v["err"].is_null(), !body.is_empty(), "{v}");
        !body.is_empty()
    }
    /// Every way in says no.
    async fn refused(&self, thread: &str, path: &str) {
        for browser in [false, true] { assert_eq!(self.resolve(thread, path, browser).await["kind"], "none", "{thread} {path}") }
        for who in [Who::Native, Who::Browser] {
            for url in [format!("/file?path={path}"), format!("/file?thread={thread}&path={path}")] {
                let r = self.get(who, &url).await;
                assert!(r.starts_with("HTTP/1.1 4"), "{who:?} {url}: {}", r.lines().next().unwrap_or(""));
            }
        }
        assert!(!self.piece(thread, path).await, "{thread} {path}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_a_bot_links_in_its_own_chat_opens() {
    let u = up("opens").await;
    let doc = u.at("trip/people.md");
    u.refused("tb", &doc).await;
    u.say("tb", "m1", "assistant", &format!("Here it is: [the people]({doc}:3)")).await;
    // (many messages later it is still found)
    for i in 0..80 { u.say("tb", &format!("n{i}"), "assistant", "More news.").await }
    for browser in [false, true] {
        for url in [doc.clone(), format!("file://{doc}"), format!("{doc}:3")] {
            let v = u.resolve("tb", &url, browser).await;
            assert_eq!((&v["kind"], &v["thread"], &v["path"], &v["project"]), (&json!("file"), &json!("tb"), &json!("trip/people.md"), &json!("")), "{url}: {v}");
            assert_eq!(v["line"], if url.ends_with(":3") { 3 } else { 0 });
        }
    }
    // the viewer's text, as the apps load it, and the same bytes from every route
    let root = crate::files::root_of(&u.hub, "tb").await.unwrap();
    assert_eq!(std::fs::read_to_string(root.join("trip/people.md")).unwrap(), DOC);
    assert_eq!(crate::files::fm::preview("people.md"), "text");
    for who in [Who::Native, Who::Browser] {
        for url in ["/files/get?thread=tb&path=trip/people.md&inline=1".to_string(), format!("/file?thread=tb&path={doc}&inline=1")] {
            let r = u.get(who, &url).await;
            assert!(r.starts_with("HTTP/1.1 200") && r.ends_with(DOC), "{who:?} {url}: {r}");
            assert!(r.to_ascii_lowercase().contains("content-type: text/"), "readable text: {r}");
        }
    }
    assert!(u.get(Who::Native, &format!("/file?path={doc}")).await.ends_with(DOC), "the apps name no thread of this machine");
    assert!(u.get(Who::Browser, &format!("/file?path={doc}")).await.starts_with("HTTP/1.1 403"), "a browser must name the chat");
    for p in [doc.as_str(), "trip/people.md"] { assert!(u.piece("tb", p).await, "{p}") }
    // office files and video: downloaded by the apps, read by its thread in a browser
    std::fs::write(u.dir.join("trip/plan.docx"), "x").unwrap();
    let plan = u.at("trip/plan.docx");
    u.say("tb", "m2", "assistant", &format!("And `{plan}`")).await;
    let v = u.resolve("tb", &plan, false).await;
    assert_eq!((&v["kind"], &v["name"], &v["size"]), (&json!("download"), &json!("plan.docx"), &json!(1)), "{v}");
    assert!(u.get(Who::Native, &format!("/file?path={}", v["path"].as_str().unwrap())).await.starts_with("HTTP/1.1 200"));
    assert_eq!(u.resolve("tb", &plan, true).await["kind"], "file");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_what_the_bot_itself_linked_in_its_own_chat() {
    let u = up("only").await;
    let doc = u.at("trip/people.md");
    for f in ["trip/draft.md", "trip/asked.md"] { std::fs::write(u.dir.join(f), "x").unwrap() }
    let other = u.dir.parent().unwrap().join("b2/trip/theirs.md");
    std::fs::write(&other, "x").unwrap();
    let other = other.to_string_lossy().into_owned();
    u.say("tb", "m1", "assistant", &format!("[people]({doc}) and the other bot's {other}")).await;
    u.say("tb", "m2", "user", &format!("open {}", u.at("trip/asked.md"))).await;
    for th in ["t1", "tc"] { u.say(th, &format!("m-{th}"), "assistant", &format!("see {doc}")).await }
    u.refused("tb", &u.at("trip/draft.md")).await;
    u.refused("tb", &u.at("trip/asked.md")).await;
    u.refused("tb", &other).await;
    u.refused("tb", &u.at("trip")).await;
    // another thread's or bot's message, and a thread that is none, open nothing
    for th in ["t1", "tc", "nobody"] {
        assert_eq!(u.resolve(th, &doc, false).await["kind"], "none", "{th}");
        for who in [Who::Native, Who::Browser] { assert!(u.get(who, &format!("/file?thread={th}&path={doc}")).await.starts_with("HTTP/1.1 4"), "{th}") }
        assert!(!u.piece(th, &doc).await, "{th}");
    }
    assert!(open(&u.hub, "tb", &doc).await.is_some());
    // the same file once it is no longer a plain file of the bot's; what was found before does not let it through
    #[cfg(unix)] {
        std::fs::hard_link(&doc, u.dir.join("trip/twin.md")).unwrap();
        u.refused("tb", &doc).await;
        std::fs::remove_file(u.dir.join("trip/twin.md")).unwrap();
        assert!(open(&u.hub, "tb", &doc).await.is_some());
        std::fs::write(u.dir.join("memory/notes.md"), "private").unwrap();
        std::fs::remove_file(&doc).unwrap();
        std::os::unix::fs::symlink(u.dir.join("memory/notes.md"), &doc).unwrap();
        u.refused("tb", &doc).await;
        std::fs::remove_file(&doc).unwrap(); std::fs::write(&doc, DOC).unwrap();
    }
    // a chat that was deleted opens nothing more
    u.hub.commit(&json!({"$":"ThreadDeleted","id":"tb","at":9})).await.unwrap();
    u.refused("tb", &doc).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn private_files_stay_shut_even_when_the_bot_links_them() {
    let u = up("private").await;
    std::fs::create_dir_all(u.dir.join("tasks")).unwrap(); std::fs::create_dir_all(u.dir.join(".git")).unwrap();
    let files = ["journal.jsonl", "memory/people.md", "memory.md", "MEMORY.md", "AGENTS.md", "CLAUDE.md", "runs/1.md", "tasks/a.md", "state.db", "bot.sqlite", "config/bot.json", "config.toml",
        ".env", "trip/.hidden.md", ".git/notes.md", "trip/token.txt", "trip/credentials.csv", "trip/passwords.md", "id_rsa", "trip/server.key", "trip/page.html"];
    let mut text = String::from("All of them:\n");
    for f in files { std::fs::write(u.dir.join(f), "private").unwrap(); text += &format!("- [it]({})\n", u.at(f)); }
    // links out of the folder and within it
    let hub_token = u.hub.cfg.home.join("token");
    for (name, to) in [("out.md", hub_token.clone()), ("in.md", u.dir.join("memory/people.md"))] { crate::plat::fs::symlink(&to, u.dir.join("trip").join(name)).unwrap(); text += &format!("- {}\n", u.at(&format!("trip/{name}"))); }
    text += &format!("- {}\n- {}\n", hub_token.display(), u.at("trip/../memory/people.md"));
    u.say("tb", "m1", "assistant", &text).await;
    for f in files.iter().copied().chain(["trip/out.md", "trip/in.md", "trip/../memory/people.md"]) { u.refused("tb", &u.at(f)).await }
    u.refused("tb", &hub_token.to_string_lossy()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removed_bot_opens_nothing() {
    let u = up("removed").await;
    let doc = u.at("trip/people.md");
    u.say("tb", "m1", "assistant", &doc).await;
    assert!(open(&u.hub, "tb", &doc).await.is_some() && open_anywhere(&u.hub, &doc).await.is_some());
    u.hub.commit(&json!({"$":"BotDeleted","id":"b1","at":9})).await.unwrap();
    u.refused("tb", &doc).await;
}
