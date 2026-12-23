//! What a person needs at a glance, from one place: what runs, what waits on them and how risky saying yes is. The Live Activity, the widgets, Siri, the phone's
//! quick bar and the car all draw this (`glance.get`), so no two surfaces disagree.
//!
//! Streamer Mode is applied here, before anything leaves the hub: names and requests go out as `•••`, and nothing can be allowed from outside the app.
use super::*;
use tokio::sync::Notify;

pub(super) const HIDDEN: &str = "•••";
const RECENT: usize = 8;

/// What a tool's name means to a person. The surfaces translate these words; a name that says nothing is only "Working".
fn doing(kind: &str) -> String {
    match kind {
        "Bash" | "shell" | "BashOutput" => "Running a command",
        "Read" | "Grep" | "Glob" | "LS" | "NotebookRead" => "Reading files",
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" | "edit" => "Editing files",
        "Agent" | "Task" => "Running a helper",
        "WebFetch" | "WebSearch" => "Searching the web",
        k if k.contains(' ') => return plain(k, 32), // already words
        _ => "Working",
    }.into()
}
/// The tool each running thread is on, and a wake for whoever draws it.
#[derive(Default)]
pub(super) struct Live {
    pub wake: Notify,
    pub tools: Mutex<HashMap<String, String>>,
}
impl crate::api::Observer for Live {
    fn committed(&self, _: &Arc<Hub>, events: &[Value], _: u32) {
        for e in events {
            let th = e["thread"].as_str().unwrap_or_default();
            match e["$"].as_str() {
                Some("SettingSet") if e["key"] == "privacy.streamer" => (),
                Some("TurnChanged") => {
                    self.tools.lock().unwrap().remove(th);
                }
                Some("ActivityLogged") if e["tone"] == "tool" => {
                    let mut tools = self.tools.lock().unwrap();
                    if tools.len() > 1024 {
                        tools.clear()
                    }
                    tools.insert(th.into(), doing(e["kind"].as_str().unwrap_or("")));
                }
                Some("AskOpened" | "AskClosed" | "DeviceRegistered" | "DeviceDropped" | "DevicePrefs") => (),
                _ => continue,
            }
            self.wake.notify_one();
        }
    }
}

fn event_at(hub: &Hub, line: usize) -> Value {
    hub.store.get(line).ok().and_then(|l| serde_json::from_str(&l).ok()).unwrap_or(Value::Null)
}
/// The newest thing a thread said, as one plain line (a finished card's summary).
pub(super) async fn summary(hub: &Hub, thread: &str) -> String {
    let seq = hub.model.read().await.threads.get(thread).and_then(|t| t.recent_assistant_seqs.last().copied());
    seq.and_then(|s| s.checked_sub(1)).map(|s| plain(event_at(hub, s as usize)["text"].as_str().unwrap_or(""), 140)).unwrap_or_default()
}

struct Row { id: String, title: String, project: String, activity: u64, turn_seq: u32, running: bool, asks: u64 }

/// The whole picture. `hide`: for a phone whose own Focus hides names, as Streamer Mode does for every phone.
pub(super) async fn snapshot(hub: &Hub, bots: &Bots, live: &Live, hide: bool) -> Value {
    let streamer = hide || hub.setting("privacy.streamer").await.as_deref() == Some("on");
    let index = crate::data::open_ask_index(hub);
    let mut open: HashMap<&str, u64> = HashMap::new();
    for (_, th, _) in &index { *open.entry(th.as_str()).or_default() += 1 }
    // Copy only the rows wanted, and let go of the model before the bots' world is taken.
    let (mut rows, mut recent, mut projects) = {
        let m = hub.model.read().await;
        let (mut rows, mut recent) = (Vec::new(), Vec::new());
        for (id, t) in m.threads.iter().filter(|(_, t)| !t.deleted && !t.archived) {
            let asks = open.get(id.as_str()).copied().unwrap_or(0);
            let row = || Row { id: id.clone(), title: plain(&t.title, 72), project: t.project.clone(), activity: t.activity, turn_seq: t.turn_seq, running: t.turn == "running", asks };
            if t.turn == "running" || asks > 0 { rows.push(row()) } else if t.activity > 0 { recent.push(row()) }
        }
        let projects: HashMap<String, String> = m.projects.iter().filter(|(_, p)| !p.removed).map(|(id, p)| (id.clone(), plain(&p.title, 48))).collect();
        (rows, recent, projects)
    };
    recent.sort_unstable_by(|a, b| b.activity.cmp(&a.activity).then_with(|| a.id.cmp(&b.id)));
    recent.truncate(RECENT * 8);
    let (mut names, bub, hidden): (HashMap<String, String>, Value, HashSet<String>) = {
        let w = bots.world_read().await;
        let keep = |id: &str| !w.private_is(id) && w.mail.run_of(id).is_none() && !id.starts_with("mailcoord-");
        rows.retain(|r| keep(&r.id));
        let hidden = recent.iter().filter(|r| !keep(&r.id)).map(|r| r.id.clone()).collect();
        let names = w.bots.values().filter(|b| !b.deleted && !b.thread.is_empty()).map(|b| (b.thread.clone(), plain(&b.name, 32))).collect();
        let uber = w.uber_bot();
        let bub = w.bots.get(&uber).map(|b| json!({"bot":uber,"thread":b.thread,"name":plain(&b.name, 32)})).unwrap_or(Value::Null);
        (names, bub, hidden)
    };
    recent.retain(|r| !hidden.contains(&r.id));
    recent.truncate(RECENT);
    if streamer {
        for r in rows.iter_mut().chain(&mut recent) { r.title = HIDDEN.into() }
        for t in projects.values_mut().chain(names.values_mut()) { *t = HIDDEN.into() }
    }
    rows.sort_unstable_by(|a, b| (a.asks == 0).cmp(&(b.asks == 0)).then_with(|| b.activity.cmp(&a.activity)).then_with(|| a.id.cmp(&b.id)));
    let tools = live.tools.lock().unwrap().clone();
    let empty = String::new();
    let draw = |r: &Row| {
        let started = if r.running { r.turn_seq.checked_sub(1).map(|s| event_at(hub, s as usize)["at"].as_u64().unwrap_or(0)).unwrap_or(0) } else { 0 };
        let doing = if r.asks > 0 { "" } else if !r.running { "" } else if streamer { "Working" } else { tools.get(&r.id).map(String::as_str).unwrap_or("Working") };
        json!({"thread":r.id,"title":r.title,"projectId":r.project,"project":projects.get(&r.project).unwrap_or(&empty),"bot":names.get(&r.id).unwrap_or(&empty),
            "state":if r.asks > 0 { "needs" } else if r.running { "running" } else { "idle" },"doing":doing,"startedAt":started,"at":r.activity,"asks":r.asks})
    };
    let mut asks = Vec::new();
    for (id, th, line) in &index {
        let Some(row) = rows.iter().find(|r| &r.id == th) else { continue };
        let e = event_at(hub, *line);
        let (kind, tool, detail) = (e["kind"].as_str().unwrap_or(""), e["tool"].as_str().unwrap_or(""), e["detail"].as_str().unwrap_or(""));
        let root = crate::data::thread_root(&*hub.model.read().await, th);
        let r = risk::risk(kind, tool, detail, &root);
        let quick = if streamer { None } else { crate::data::quick_approval(hub, &root, th, id) };
        asks.push(json!({"id":id,"thread":th,"title":row.title,"projectId":row.project,"project":projects.get(&row.project).unwrap_or(&empty),"bot":names.get(th).unwrap_or(&empty),
            "kind":kind,"tool":if streamer { "" } else { tool },"text":if streamer { HIDDEN.to_string() } else { plain(detail, 240) },
            "quick":quick,"risk":r.word(),"at":e["at"]}));
    }
    let threads: Vec<Value> = rows.iter().take(24).map(draw).collect();
    let mut per: HashMap<&str, (u64, u64)> = HashMap::new();
    for r in &rows { let x = per.entry(r.project.as_str()).or_default(); if r.running { x.0 += 1 } x.1 += r.asks }
    let mut pulse: Vec<Value> = projects.iter().map(|(id, title)| { let (run, need) = per.get(id.as_str()).copied().unwrap_or_default(); json!({"id":id,"title":title,"running":run,"asks":need}) }).collect();
    pulse.sort_by_cached_key(|p| (std::cmp::Reverse(p["asks"].as_u64()), std::cmp::Reverse(p["running"].as_u64()), p["title"].as_str().unwrap_or("").to_lowercase()));
    pulse.truncate(24);
    let max_mb = crate::files::attach::mb(&hub.setting(crate::files::attach::KEY).await.unwrap_or_default());
    static NAME: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();
    let name = if streamer { String::new() } else { NAME.get_or_init(crate::net::botnet::name).await.clone() };
    json!({"at":now_s(),"name":name,"streamer":streamer,"maxMb":max_mb,"hub":hub_url(),"bub":bub,"running":rows.iter().filter(|r| r.running).count(),"pending":asks.len(),
        "threads":threads,"asks":asks,"recent":recent.iter().map(draw).collect::<Vec<_>>(),"projects":pulse})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_tools_name_is_said_in_words() {
        for (k, w) in [("Agent", "Running a helper"), ("Task", "Running a helper"), ("Bash", "Running a command"), ("Edit", "Editing files"), ("Running tests", "Running tests"), ("mcp__x__y", "Working"), ("tool", "Working"), ("", "Working")] {
            assert_eq!(doing(k), w, "{k}");
        }
    }
}
