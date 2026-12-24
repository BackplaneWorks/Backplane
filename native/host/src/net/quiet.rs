//! Acknowledged state belongs to exactly one authenticated socket. Absence of
//! a negotiated socket leaves all polling and HTTP fallback decisions intact.
use serde_json::Value;
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
};
use tokio::sync::Notify;
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Poll {
    Uber,
    Settings,
    Projects,
    Mesh,
    Registry,
    Address,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Action {
    Full,
    Check,
    Skip,
}
impl Poll {
    pub const fn interval(self) -> u64 {
        match self {
            Self::Uber | Self::Settings => 15,
            Self::Projects => 60,
            Self::Mesh => 30,
            Self::Registry | Self::Address => 600,
        }
    }
    fn refresh(self) -> u64 {
        match self {
            // Three rounds, well inside the 120 s lease. The separate
            // home.state heartbeat and the lease protocol never use this.
            Self::Uber => 45,
            Self::Registry | Self::Settings => 600,
            Self::Mesh | Self::Projects | Self::Address => 900,
        }
    }
}
pub(crate) const PING: u64 = 25;
pub(crate) const FIND: u64 = 120;
pub(crate) fn version(v: &str) -> Option<String> {
    (!v.trim().is_empty()).then(|| v.to_owned())
}
pub(crate) fn digest(v: &Value) -> String {
    super::farblob::sha256_hex(v.to_string().as_bytes())
}
#[derive(Default)]
pub(crate) struct Wake {
    pub sync: Notify,
    pub mesh: Notify,
    pub projects: Notify,
}
impl Wake {
    pub fn connected(&self) {
        self.sync.notify_one();
        self.mesh.notify_one();
        self.projects.notify_one();
    }
    pub fn committed(&self, events: &[Value]) {
        for e in events {
            match e["$"].as_str().unwrap_or("") {
                "UberOp" => self.sync.notify_one(),
                "SettingSet" if e["key"] == "uber.uid" || e["key"] == "home.at" => {
                    self.sync.notify_one()
                }
                "ProjectStateSet" => {}
                s if s.starts_with("Project") || s.starts_with("Thread") => {
                    self.projects.notify_one()
                }
                s if s.starts_with("Peer") => self.mesh.notify_one(),
                _ => {}
            }
        }
    }
}
#[derive(Default)]
struct State {
    generation: u64,
    last: Option<(u64, String, Value)>,
}
#[derive(Default)]
pub(crate) struct Memo {
    #[cfg(test)]
    pub reused: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    pub deltas: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    pub tables: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    pub streams: std::sync::atomic::AtomicUsize,
    pub version: std::sync::OnceLock<String>,
    pub advertised_mesh: Mutex<Option<String>>,
    polls: Mutex<HashMap<Poll, State>>,
}
impl Memo {
    pub fn invalidate(&self, poll: Poll) {
        let mut all = self.polls.lock().unwrap();
        let s = all.entry(poll).or_default();
        s.generation += 1;
        s.last = None;
    }
}
pub(crate) struct Plan {
    pub action: Action,
    pub cached: Value,
    pub negotiated: bool,
    ticket: Option<(Arc<Memo>, Poll, u64, u64, String)>,
}
impl Plan {
    pub fn for_peer(home: &Path, link: &str, poll: Poll, key: String) -> Self {
        Self::new(
            super::peerws::memo(home, link),
            poll,
            key,
            crate::hub::now_ms() / 1000,
        )
    }
    pub fn new(memo: Option<Arc<Memo>>, poll: Poll, key: String, now: u64) -> Self {
        let mut plan = Self {
            action: Action::Full,
            cached: Value::Null,
            negotiated: memo.is_some(),
            ticket: None,
        };
        if let Some(m) = memo {
            let mut all = m.polls.lock().unwrap();
            let s = all.entry(poll).or_default();
            if let Some((at, old, v)) = &s.last {
                if *old == key && now >= *at {
                    if now - at < poll.refresh() {
                        plan.action = Action::Skip;
                        plan.cached = v.clone();
                        return plan;
                    }
                    if matches!(poll, Poll::Settings | Poll::Registry) {
                        plan.action = Action::Check
                    }
                }
            }
            // An invalidation or a later attempt must win over an old reply.
            s.generation += 1;
            s.last = None;
            plan.ticket = Some((m.clone(), poll, s.generation, now, key));
        }
        plan
    }
    pub fn ack(self, value: Value) {
        if let Some((m, poll, g, at, key)) = self.ticket {
            let mut all = m.polls.lock().unwrap();
            let s = all.entry(poll).or_default();
            if s.generation == g {
                s.last = Some((at, key, value))
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changed_failed_stale_and_reconnected_polls_are_full() {
        for p in [
            Poll::Uber,
            Poll::Settings,
            Poll::Projects,
            Poll::Mesh,
            Poll::Registry,
            Poll::Address,
        ] {
            let m = Arc::new(Memo::default());
            let plan = |key: &str, t| Plan::new(Some(m.clone()), p, key.into(), t);
            assert_eq!(Plan::new(None, p, "a".into(), 0).action, Action::Full);
            let stale = plan("a", 0);
            m.invalidate(p);
            stale.ack(Value::Null);
            assert_eq!(plan("a", 1).action, Action::Full);
            plan("a", 2).ack(Value::Null);
            assert_eq!(plan("a", 3).action, Action::Skip);
            assert_eq!(plan("b", 4).action, Action::Full);
            assert_eq!(plan("a", 5).action, Action::Full);
            plan("a", 6).ack(Value::Null);
            assert_ne!(plan("a", 6 + p.refresh()).action, Action::Skip);
            assert_eq!(
                Plan::new(Some(Arc::default()), p, "a".into(), 7).action,
                Action::Full
            );
        }
    }
}

#[cfg(test)]
pub(super) async fn exercise(a: &Arc<crate::hub::Hub>, b: &Arc<crate::hub::Hub>, link: &str) {
    use super::settings_sync;
    use crate::api::Fut;
    use crate::bots::{Bots, ubsync};
    use serde_json::json;
    struct Idle;
    impl crate::bots::Inbox for Idle {
        fn deliver<'a>(
            &'a self,
            _: &'a str,
            _: &'a str,
            _: &'a str,
            _: Option<(String, String, String)>,
        ) -> Fut<'a, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }
        fn stop<'a>(&'a self, _: &'a str) -> Fut<'a, ()> {
            Box::pin(async {})
        }
        fn ride<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> Fut<'a, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }
        fn note<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> Fut<'a, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }
    }
    crate::settings::start(a.clone(), None);
    settings_sync::sync_with(a, link).await.unwrap();
    settings_sync::sync_with(a, link).await.unwrap();
    let (mut client, _) = a.connect(false);
    let response = a
        .request_here(
            &mut client,
            &json!({"id":120,"m":"setting.set","p":{"key":"ui.theme","value":"dark"}}),
        )
        .await;
    assert!(
        response
            .iter()
            .any(|v| v["t"] == "reply" && v["ok"] == true),
        "{response:?}"
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while b.setting("ui.theme").await.as_deref() != Some("dark") {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await
        }
    })
    .await
    .expect("setting.set pushes through an acknowledged session");
    for (hub, mid) in [(a, "ma"), (b, "mb")] {
        hub.commit_many(&[
            json!({"$":"SettingSet","key":"machine.id","value":mid,"at":1}),
            json!({"$":"UberSet","bot":"bub","uid":"u","at":1}),
        ])
        .await
        .unwrap();
    }
    let ba = Bots::start_with(a.clone(), Arc::new(Idle)).await;
    let bb = Bots::start_with(b.clone(), Arc::new(Idle)).await;
    let mut peer = None;
    ubsync::sync_with(a, link, &mut peer).await.unwrap();
    ubsync::sync_with(a, link, &mut peer).await.unwrap();
    a.commit(&json!({"$":"UberOp","uid":"u","origin":"ma","n":1,"stamp":"0000000002.000000.ma","op":crate::bots::uber::b_lease("ma",2),"at":2})).await.unwrap();
    ubsync::sync_with(a, link, &mut peer).await.unwrap();
    assert_eq!(bb.world().await.vv("u", "ma"), 1);
    // Use the authenticated socket for bots.hello. The extra route is
    // discoverable through B only, with no third server or external network.
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
    struct Links {
        home: std::path::PathBuf,
        link: String,
        extra: AtomicBool,
        full: AtomicUsize,
    }
    impl crate::bots::mail::owner::OwnerLink for Links {
        fn post<'a>(&'a self, link: &'a str, body: String) -> Fut<'a, Option<(u16, String)>> {
            Box::pin(async move {
                if link != self.link {
                    return None;
                }
                let req: Value = serde_json::from_str(&body).unwrap();
                if req["m"] == "bots.hello" && req["p"]["flat"] != true {
                    self.full.fetch_add(1, Relaxed);
                }
                super::peerws::call(&self.home, link, "/far/rpc", &body).await
            })
        }
        fn machines(&self) -> Vec<(String, String, String)> {
            let mut v = vec![(self.link.clone(), "peer".into(), "http://peer:3799".into())];
            if self.extra.load(Relaxed) {
                v.push(("third".into(), "third".into(), "http://third:3799".into()));
            }
            v
        }
    }
    let owner = |home: &Path| {
        Arc::new(Links {
            home: home.into(),
            link: link.into(),
            extra: AtomicBool::new(false),
            full: AtomicUsize::new(0),
        })
    };
    let la = owner(&a.cfg.home);
    let lb = owner(&b.cfg.home);
    ba.set_owner_link(la.clone());
    bb.set_owner_link(lb.clone());
    for _ in 0..2 {
        assert!(ba.mesh_candidates().await.is_empty())
    }
    assert_eq!(la.full.load(Relaxed), 1);
    lb.extra.store(true, Relaxed);
    bb.notify_mesh_changes();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let via = ba.mesh_candidates().await;
            if !via.is_empty() {
                assert_eq!(via[0]["url"], "http://third:3799");
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("a mesh change invalidates the cached hello");
    assert_eq!(la.full.load(Relaxed), 2);

    // Hold a stale machine_list response while registry.put replaces it.
    #[derive(Default)]
    struct Projects {
        started: Notify,
        release: Notify,
        calls: AtomicUsize,
    }
    impl crate::api::FarMcp for Projects {
        fn serve<'a>(
            &'a self,
            _: &'a str,
            _: &'a str,
            tool: &'a str,
            _: &'a Value,
        ) -> Fut<'a, (bool, Value)> {
            Box::pin(async move {
                assert_eq!(tool, "machine_list");
                if self.calls.fetch_add(1, Relaxed) == 0 {
                    self.started.notify_one();
                    self.release.notified().await;
                }
                (
                    true,
                    json!({"projects":[{"id":"old","origin":"example.org/old"}]}),
                )
            })
        }
    }
    let server = Arc::new(Projects::default());
    a.set_far_mcp(server.clone());
    let pushes = async {
        server.started.notified().await;
        for n in 0..2 {
            let rows = json!({"machine":"wire-test","seen":10+n,"projects":[{"id":format!("p{n}"),"origin":format!("example.org/repo{n}"),"key":format!("repo{n}")}],"threads":[]});
            let (code, raw) = a.far_raw(link, "registry.put", &json!({"rows":rows})).await;
            assert_eq!(code, 200);
            assert_eq!(serde_json::from_str::<Value>(&raw).unwrap()["ok"], true);
            assert_eq!(
                b.mirrors().origin(&format!("{link}~p{n}")),
                format!("example.org/repo{n}")
            );
        }
        server.release.notify_one();
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(crate::mirror::ask_origins(b, link), pushes);
        crate::mirror::ask_origins(b, link).await;
    })
    .await
    .expect("machine_list and registry.put complete concurrently");
    assert_eq!(server.calls.load(Relaxed), 1);
    assert!(b.mirrors().origin(&format!("{link}~old")).is_empty());
    assert!(b.mirrors().origin(&format!("{link}~p0")).is_empty());
    assert_eq!(
        b.mirrors().origin(&format!("{link}~p1")),
        "example.org/repo1"
    );
}

#[tokio::test]
async fn project_state_set_does_not_wake_projects() {
    let w = Wake::default();
    w.committed(&[serde_json::json!({
        "$": "ProjectStateSet",
        "id": "p1",
        "disposition": "priority",
        "at": 100
    })]);
    // No permit should be stored on `w.projects`.
    let woken = tokio::time::timeout(
        std::time::Duration::from_millis(20),
        w.projects.notified(),
    )
    .await
    .is_ok();
    assert!(!woken, "ProjectStateSet must not wake quiet.projects");

    // ProjectCreated and ThreadCreated must still wake `w.projects`.
    w.committed(&[serde_json::json!({"$": "ProjectCreated", "id": "p2", "title": "P2", "root": "/p2", "at": 101})]);
    tokio::time::timeout(std::time::Duration::from_millis(50), w.projects.notified())
        .await
        .expect("ProjectCreated should wake quiet.projects");

    w.committed(&[serde_json::json!({"$": "ThreadCreated", "id": "t2", "project": "p2", "title": "T2", "at": 102})]);
    tokio::time::timeout(std::time::Duration::from_millis(50), w.projects.notified())
        .await
        .expect("ThreadCreated should wake quiet.projects");
}
