//! The sandbox's calls, for every client: `sandbox.page` (Settings' rows, the same the desktop's presenter draws), `sandbox.page.act`
//! (a press on them), `sandbox.thread` (a thread's badge and its inspection sheet). A thread on a linked machine is asked of that
//! machine (net/far.rs), so its badge is the sandbox of the machine that runs its agent.
use super::{policy, probe, view};
use crate::{api::{Caller, Fut, RpcHandler}, hub::{now_ms, Hub}};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

pub struct SandboxRpc { pub agents: Arc<crate::agents::Agents> }

/// Probe this machine (off the async threads) and tell every view.
pub async fn probe_and_publish(hub: &Arc<Hub>, again: bool) -> Arc<super::Caps> {
    let c = if again { tokio::task::spawn_blocking(probe::refresh).await.unwrap_or_else(|_| Arc::new(super::Caps::default())) } else { super::caps_now().await };
    hub.set_info(view::INFO, &view::caps_json(&c).to_string()).await; hub.bump_views();
    c
}
/// An old answer that ran out of time, asked anew and shown.
pub async fn look_again(hub: &Arc<Hub>) {
    if let Ok(Some(c)) = tokio::task::spawn_blocking(probe::again).await { hub.set_info(view::INFO, &view::caps_json(&c).to_string()).await; hub.bump_views(); }
}
/// This machine's name, for a badge on another machine's screen.
fn machine() -> String { std::env::var("BACKPLANE_NAME").ok().filter(|n| !n.is_empty()).or_else(|| std::fs::read_to_string("/proc/sys/kernel/hostname").ok().map(|h| h.trim().to_string()).filter(|h| !h.is_empty())).or_else(|| std::env::var("COMPUTERNAME").ok()).or_else(|| std::env::var("HOSTNAME").ok()).unwrap_or_else(|| "this machine".into()) }

impl SandboxRpc {
    fn home(&self) -> PathBuf { PathBuf::from(&self.agents.host.user_home) }
    async fn page(&self, hub: &Arc<Hub>) -> Value {
        let caps = super::caps_now().await; let home = self.home();
        let w = self.agents.world().await;
        let mut projects: Vec<(String, String)> = w.projects.iter().filter(|(_, (_, removed))| !*removed).map(|(id, (title, _))| (id.clone(), title.clone())).collect();
        projects.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then(a.0.cmp(&b.0)));
        let get = |k: &str| w.setting(k).to_string();
        let rows = view::rows(&get, &view::Page { caps: Some(&caps), projects: &projects, home: &home, draft: &|_| String::new() });
        let (_, st) = view::next_status(&get, "", &home, &caps);
        let _ = hub;
        json!({"rows": rows, "status": view::status_view(&st, &caps), "machine": machine(), "applies": view::APPLIES,
            "findings": probe::findings(&caps).iter().map(|f| json!({"name": f.name, "state": f.state, "detail": f.detail, "fix": f.fix})).collect::<Vec<_>>()})
    }
    async fn thread(&self, th: &str) -> Value {
        let caps = super::caps_now().await; let home = self.home();
        let w = self.agents.world().await;
        let project = w.threads.get(th).map(|t| t.project.clone()).unwrap_or_default();
        let title = w.projects.get(&project).map(|p| p.0.clone()).unwrap_or_default();
        let get = |k: &str| w.setting(k).to_string();
        let (p, st) = view::next_status(&get, &project, &home, &caps);
        let running = view::active_of(th);
        view::thread_view(&st, &p.rw, running.as_ref(), &caps, &home, &machine(), (&project, &title), p.profile_from_project)
    }
    /// The settings a press writes, checked as `setting.set` checks them, in one batch.
    async fn write(&self, hub: &Arc<Hub>, sets: Vec<(String, String)>) -> Result<(), String> {
        let home = self.home();
        for (k, v) in &sets { if !k.starts_with("sandbox.") { return Err("Only sandbox settings are changed here.".into()) } policy::validate_setting(k, v, &home)? }
        let at = now_ms() / 1000;
        let batch: Vec<Value> = sets.iter().map(|(k, v)| json!({"$":"SettingSet","key":k,"value":v,"at":at})).collect();
        hub.commit_many(&batch).await.map_err(|e| format!("{e:#}"))?; hub.bump_views(); Ok(())
    }
}
impl RpcHandler for SandboxRpc {
    fn methods(&self) -> &'static [&'static str] { &["sandbox.page", "sandbox.page.act", "sandbox.thread"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let ok = |mut v: Value| { v["t"] = json!("reply"); v["id"] = id.clone(); v["ok"] = json!(true); vec![v] };
            let no = |e: String| vec![json!({"t":"reply","id":id,"ok":false,"error":e})];
            match method {
                "sandbox.page" => ok(self.page(hub).await),
                "sandbox.thread" => { let th = p["thread"].as_str().unwrap_or(""); if th.is_empty() { return no("Which thread?".into()) } ok(self.thread(th).await) }
                _ => {
                    let (action, value, project) = (p["action"].as_str().unwrap_or(""), p["value"].as_str().unwrap_or(""), p["project"].as_str().unwrap_or(""));
                    let typed = p["fields"].as_object().and_then(|f| f.values().filter_map(Value::as_str).find(|t| !t.trim().is_empty())).unwrap_or("");
                    let done: Result<(), String> = match action {
                        "sandbox-recheck" => { probe_and_publish(hub, true).await; Ok(()) }
                        "setting" => match value.split_once('=') { Some((k, v)) => self.write(hub, vec![(k.to_string(), v.to_string())]).await, None => Err("A setting is key=value.".into()) },
                        _ => { let sets = { let w = self.agents.world().await; let get = |k: &str| w.setting(k).to_string(); view::act(&get, &self.home(), action, value, typed, project) };
                            match sets { Ok(s) => self.write(hub, s).await, Err(e) => Err(e) } }
                    };
                    match done { Ok(()) => ok(self.page(hub).await), Err(e) => no(e) }
                }
            }
        })
    }
}
