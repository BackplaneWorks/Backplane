//! `git.auto_push` (#1171): whether the hub pushes the design commits it makes at a turn's end or a save (kicad/canonical.rs `commit_design`) to
//! the branch's upstream. Off unless the person turns it on ("on"); auto-commit itself is unchanged and stays local. Nothing else in the hub
//! pushes on its own: Commit & push, PR and a release's Publish are presses (files/git.rs, files/rv.rs).
//! With it off, a project's page says how many commits its main checkout has that the upstream lacks, with Push (`project.push`).
//! An install that predates the setting pushed on its own; on its first start with this version (`boot`) it is marked for a one-time notice
//! (`git.auto_push.notice`: "due"; a new install, or one where the setting was already chosen: "none"). The notice is offered while it is due and
//! the setting unchosen; drawn, Close or Settings writes "closed", and it never comes back.
use crate::{api::{Caller, Fut, RpcHandler}, hub::{now_ms, Hub}};
use serde_json::{json, Value};
use std::sync::Arc;

pub const KEY: &str = "git.auto_push";
pub const NOTICE: &str = "git.auto_push.notice";
pub const TOKEN: &str = "git-autopush-notice-1";
pub const TEXT: &str = "Backplane no longer pushes automatically. Turn it on in Settings if you want it.";

/// Push on its own: only when the person turned it on.
pub fn on(v: &str) -> bool { v == "on" }
/// What the first start of this version writes to `NOTICE` (None: it was written before). `existing`: the home was in use before (settings/telemetry.rs
/// `existing_hub`); `chosen`: the setting as it stands, a value the person (or their own setup) set already.
pub fn boot_mark(existing: bool, notice: &str, chosen: &str) -> Option<&'static str> {
    if !notice.is_empty() { return None }
    Some(if existing && chosen.is_empty() { "due" } else { "none" })
}
/// The notice as the clients draw it (screens/tmnotice.rs), null for none.
pub fn offer(notice: &str, chosen: &str) -> Value {
    if notice != "due" || !chosen.is_empty() { return Value::Null }
    json!({"token": TOKEN, "text": TEXT, "settings": "Settings", "act": "gitpush.notice.act", "page": "git"})
}
/// What a press on the notice writes: Close and Settings close it for good (drawing it changes nothing: it stays until it is answered).
pub fn act(notice: &str, token: &str, action: &str) -> Option<&'static str> {
    (notice == "due" && token == TOKEN && matches!(action, "close" | "settings")).then_some("closed")
}

async fn get(hub: &Hub, k: &str) -> String { hub.setting(k).await.unwrap_or_default() }
/// The first start with this version: an install that predates the setting is marked for the notice.
pub async fn boot(hub: &Arc<Hub>) {
    if crate::copy::on() { return }
    let existing = crate::settings::telemetry::existing_hub(hub).await;
    if let Some(m) = boot_mark(existing, &get(hub, NOTICE).await, &get(hub, KEY).await) {
        let _ = hub.commit_many(&[json!({"$":"SettingSet","key":NOTICE,"value":m,"at":now_ms() / 1000})]).await;
    }
}
pub async fn offer_now(hub: &Hub) -> Value { offer(&get(hub, NOTICE).await, &get(hub, KEY).await) }
/// After a change: every client hears the notice as it now stands.
pub async fn changed(hub: &Arc<Hub>) { let o = offer_now(hub).await; hub.push_all(&json!({"t":"gitpush.notice","notice":o})); }

/// `project.push {project}`: the project page's Push, the main checkout's branch to its upstream.
async fn push_project(hub: &Arc<Hub>, project: &str, id: &Value) -> Value {
    let error = |why: &str| json!({"t":"reply","id":id,"ok":false,"error":why});
    let root = { let m = hub.model().await; m.projects.get(project).filter(|p| !p.removed).map(|p| p.root.clone()) };
    let Some(root) = root else { return error("unknown project") };
    // Only the folder probe can outlive a refused press. Never queue Git behind it.
    const NO_BRANCH: &str = "the project's folder is not a git checkout on a branch";
    match crate::files::reach::ask(&root).await {
        Err(silent) => return silent.reply(id, ""),
        Ok(false) => return error(NO_BRANCH),
        Ok(true) => {}
    }
    let Some((top, branch)) = crate::files::kicad::canonical::main_branch(&root).await else { return error(NO_BRANCH) };
    crate::wire::beside::network().await;
    let to = crate::files::kicad::canonical::push_upstream(&top, &branch).await;
    if to.is_empty() { return error(&format!("{branch} has no upstream to push to")) }
    if to.starts_with("not pushed: ") { return error(&to) }
    let left = crate::files::kicad::canonical::unpushed(&root).await.map_or(0, |(n, _)| n);
    json!({"t":"reply","id":id,"ok":true,"result":{"pushed":to,"unpushed":left}})
}

pub struct AutoPushRpc;
impl RpcHandler for AutoPushRpc {
    fn methods(&self) -> &'static [&'static str] { &["gitpush.notice", "gitpush.notice.act", "project.push"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let g = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            match m {
                "gitpush.notice" => vec![json!({"t":"reply","id":id,"ok":true,"result":{"notice":offer_now(hub).await}})],
                "gitpush.notice.act" => {
                    if let Some(v) = act(&get(hub, NOTICE).await, &g("token"), &g("action")) {
                        if let Err(e) = hub.commit_many(&[json!({"$":"SettingSet","key":NOTICE,"value":v,"at":now_ms() / 1000})]).await { return vec![json!({"t":"reply","id":id,"ok":false,"error":format!("{e:#}")})] }
                        changed(hub).await;
                    }
                    vec![json!({"t":"reply","id":id,"ok":true,"result":{}})]
                }
                _ => vec![push_project(hub, &g("project"), id).await],
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn off_unless_turned_on() { assert!(!on("") && !on("off") && on("on")); }
    #[test] fn an_upgraded_install_gets_off_and_the_notice_once_a_new_one_neither() {
        // existing, never chose: OFF (unset) and the notice is due
        assert_eq!(boot_mark(true, "", ""), Some("due")); assert!(!on(""));
        // existing that chose already (the person's own hubs set on): kept, no notice
        assert_eq!(boot_mark(true, "", "on"), Some("none")); assert!(on("on"));
        // a new install: off, no notice; and the mark is written once
        assert_eq!(boot_mark(false, "", ""), Some("none"));
        for n in ["due", "none", "closed"] { assert_eq!(boot_mark(true, n, ""), None, "{n}") }
        // offered while due and unchosen
        assert_eq!(offer("due", "")["token"], TOKEN); assert_eq!(offer("due", "")["text"], TEXT);
        assert!(offer("due", "off").is_null() && offer("due", "on").is_null() && offer("none", "").is_null() && offer("closed", "").is_null());
        // Close or Settings closes it for good; drawing it or a stale token does not
        assert_eq!(act("due", TOKEN, "close"), Some("closed")); assert_eq!(act("due", TOKEN, "settings"), Some("closed"));
        assert_eq!(act("due", TOKEN, "shown"), None); assert_eq!(act("due", "other", "close"), None); assert_eq!(act("closed", TOKEN, "close"), None);
        assert!(offer("closed", "").is_null(), "never again");
    }
}

#[cfg(test)]
mod project_push_tests {
    use super::*;
    use crate::{files::{git, reach}, hub::Cfg, presenter::Canned};
    use std::{path::Path, process::Command, time::Duration};

    fn local(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git").current_dir(dir)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false"])
            .args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap().trim().into()
    }

    async fn press(hub: &Arc<Hub>, project: &str, id: u64) -> Value {
        let who = Caller { gen: "1".into(), client: 1 };
        AutoPushRpc.call(hub, &who, &json!(id), "project.push", &json!({"project":project})).await.remove(0)
    }

    #[tokio::test]
    async fn project_push_refuses_before_git_and_recovery_needs_a_new_press() {
        let home = crate::plat::tmp::dir("push-home");
        let repo = crate::plat::tmp::dir("push-repo");
        let bare = crate::plat::tmp::dir("push-bare");
        let root = repo.to_string_lossy().into_owned();
        local(&bare, &["init", "--bare", "-q", "-b", "main"]);
        local(&repo, &["init", "-q", "-b", "main"]);
        local(&repo, &["commit", "--allow-empty", "-qm", "base"]);
        local(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
        local(&repo, &["push", "-qu", "origin", "main"]);
        let upstream = || local(&bare, &["rev-parse", "refs/heads/main"]);
        let base = upstream();
        local(&repo, &["commit", "--allow-empty", "-qm", "pending"]);
        let pending = local(&repo, &["rev-parse", "HEAD"]);
        assert_ne!(base, pending);

        let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(),
            listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        // Register after startup so cache warmups cannot contribute Git calls to the measurement.
        hub.commit_many(&[
            json!({"$":"ProjectCreated","id":"p1","title":"local","root":root,"at":1}),
            json!({"$":"ProjectCreated","id":"p2","title":"missing","root":home.join("missing"),"at":1}),
        ]).await.unwrap();
        assert_eq!(press(&hub, "p2", 1).await, json!({"t":"reply","id":1,"ok":false,
            "error":"the project's folder is not a git checkout on a branch"}));

        let quiet = reach::tests::silence(&root);
        let before = git::started(&root);
        let refused = press(&hub, "p1", 2).await;
        assert_eq!(git::started(&root), before, "a silent project must refuse before Git");
        assert_eq!(refused, reach::Silent(root.clone()).reply(&json!(2), ""));
        assert_eq!(upstream(), base);

        drop(quiet);
        tokio::time::timeout(Duration::from_secs(5), async {
            while reach::since(&root).is_some() { tokio::time::sleep(Duration::from_millis(5)).await }
        }).await.expect("folder probe finished");
        assert_eq!(git::started(&root), before, "recovery must not resume the old press");
        assert_eq!(upstream(), base);

        assert_eq!(press(&hub, "p1", 3).await, json!({"t":"reply","id":3,"ok":true,
            "result":{"pushed":"origin/main","unpushed":0}}));
        assert_eq!(upstream(), pending);
    }
}
