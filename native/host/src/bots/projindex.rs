//! The uberbot's live project index: the `<projects>` block its every turn starts with (`Mailroom::turn_block`), one line a project, from what the
//! log holds (`projstate`), each project's newest thread activity (the hub's model) and the goal in its `.backplane/intent.md` (`Intents`, a cache
//! refreshed off the runtime's threads). `render` is pure and never returns more than its budget, however many projects there are: priority and
//! active projects get a line each while there is room, by recency, and the rest fold into counted lines of names.
use super::projstate::{flat, noted_ev, set_ev, turn_line, ProjectState, DISPOSITIONS, EVENT};
use super::{mail::route::Facts, rpc::Bots, world::World};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{atomic::{AtomicU64, Ordering}, Arc, Mutex, OnceLock, Weak};

/// The most characters the block takes in a turn (about 1,500 tokens), with 10 projects or 1,000.
pub const BUDGET: usize = 6000;
/// The most a folded line takes, and what is held back for the line of projects that got no line of their own.
const FOLD: usize = 420;
const OVERFLOW_MIN: usize = 160;
const LEGEND: &str = "Every project of the person's, as the hub has it now (set a disposition, next action or goal with project_state_set; project_list has folders and filtering).\nname [id] | disposition | last active | goal | state (what its newest finished turn left) | next";

/// A project as the index shows it.
#[derive(Clone, Debug, Default)]
pub struct Row { pub id: String, pub name: String, pub state: ProjectState, pub intent_goal: String, pub last_active: u64, pub running: usize }
impl Row {
    fn rank(&self) -> usize { DISPOSITIONS.iter().position(|d| *d == self.state.disposition()).unwrap_or(1) }
    /// set aside, and a thread has worked in it since
    fn woke(&self) -> bool { self.rank() > 1 && self.last_active > self.state.set_at }
    fn goal(&self) -> &str { if self.state.goal.is_empty() { &self.intent_goal } else { &self.state.goal } }
}

fn chars(s: &str) -> usize { s.chars().count() }
/// A field inside the block: one safe line that cannot close the block's tag or split pipe columns.
fn field(s: &str, max: usize) -> String { flat(s, max).replace('<', "‹").replace('>', "›").replace('|', "¦") }
pub fn age(now: u64, at: u64) -> String {
    if at == 0 { return "never".into() }
    let d = now.saturating_sub(at);
    match d { 0..=89 => "now".into(), 90..=3599 => format!("{}m", d / 60), 3600..=172_799 => format!("{}h", d / 3600), 172_800..=1_209_599 => format!("{}d", d / 86_400), 1_209_600..=31_535_999 => format!("{}w", d / 604_800), _ => format!("{}y", d / 31_536_000) }
}
fn line(r: &Row, now: u64) -> String {
    let name = field(&r.name, 36);
    let head = if r.id.is_empty() { name } else { format!("{name} [{}]", field(&r.id, 28)) };
    let act = match r.running { 0 => age(now, r.last_active), 1 => "running".into(), n => format!("{n} running") };
    let mut s = format!("{head} | {} | {act}", r.state.disposition());
    for (k, v, max) in [("goal", r.goal(), 90), ("state", r.state.last_state.as_str(), 110), ("next", r.state.next_action.as_str(), 110)] { if !v.is_empty() { s.push_str(&format!(" | {k}: {}", field(v, max))) } }
    s
}
/// `label (n): a, b, +k more`, in at most `cap` characters; the names that do not fit are counted.
fn fold(label: &str, n: usize, names: &[String], cap: usize) -> String {
    let mut s = format!("{label} ({n})"); let mut shown = 0;
    for name in names {
        let left = n - shown - 1;
        let tail = if left > 0 { chars(&format!(", +{left} more")) } else { 0 };
        if chars(&s) + 2 + chars(name) + tail > cap { break }
        s.push_str(if shown == 0 { ": " } else { ", " }); s.push_str(name); shown += 1;
    }
    if shown < n && !names.is_empty() { s.push_str(&format!("{}+{} more", if shown == 0 { ": " } else { ", " }, n - shown)) }
    s.chars().take(cap).collect()
}

/// The block: "" with no project. Never longer than `budget` characters (a budget under the frame itself gives the frame alone).
pub fn render(rows: &[Row], now: u64, budget: usize) -> String {
    if rows.is_empty() { return String::new() }
    let mut rs: Vec<&Row> = rows.iter().collect();
    rs.sort_by(|a, b| a.rank().cmp(&b.rank()).then((b.running > 0).cmp(&(a.running > 0))).then(b.last_active.cmp(&a.last_active)).then(a.name.cmp(&b.name)));
    let (head, tail) = (format!("<projects count=\"{}\">\n{LEGEND}", rs.len()), "</projects>");
    let avail = budget.saturating_sub(chars(&head) + 1 + chars(tail));
    // the projects set aside, a line a disposition: the ones a thread worked in since come first, marked; an archived project is named only then
    let mut aside: Vec<String> = vec![];
    for (rank, label) in [(2, "snoozed"), (3, "settled"), (4, "archived")] {
        let mut of: Vec<&&Row> = rs.iter().filter(|r| r.rank() == rank).collect();
        if of.is_empty() { continue }
        of.sort_by_key(|r| !r.woke());
        let names: Vec<String> = of.iter().filter(|r| rank < 4 || r.woke()).map(|r| format!("{}{}", if r.woke() { "*" } else { "" }, field(&r.name, 32))).collect();
        aside.push(fold(label, of.len(), &names, FOLD));
    }
    if rs.iter().any(|r| r.woke()) { aside.push("* a thread has worked in it since it was set aside".into()) }
    let mut used: usize = aside.iter().map(|l| chars(l) + 1).sum();
    // priority, then active, by recency: a line each while there is room, the rest as names with their age
    let front: Vec<&&Row> = rs.iter().filter(|r| r.rank() < 2).collect();
    let mut lines: Vec<String> = vec![];
    for (i, r) in front.iter().enumerate() {
        let l = line(r, now);
        let hold = if i + 1 < front.len() { OVERFLOW_MIN + 1 } else { 0 };
        if used + chars(&l) + 1 + hold > avail {
            let cap = FOLD.min(avail.saturating_sub(used + 1));
            if cap > 0 {
                let rest = &front[i..];
                let names: Vec<String> = rest.iter().map(|r| format!("{} {}", field(&r.name, 32), age(now, r.last_active))).collect();
                let l = fold("not shown in detail, by recency", rest.len(), &names, cap);
                if !l.is_empty() { lines.push(l) }
            }
            break
        }
        used += chars(&l) + 1; lines.push(l);
    }
    let mut body = String::new();
    let mut body_chars = 0usize;
    for l in lines.into_iter().chain(aside) {
        let need = chars(&l) + 1;
        if body_chars + need > avail { continue }
        body.push_str(&l); body.push('\n'); body_chars += need;
    }
    format!("{head}\n{body}{tail}")
}

/// The goal a project's intent file gives: the first paragraph under its `# Goal` heading (of the file, when it has no such heading), as one line.
pub fn goal_of(text: &str) -> String {
    let heading = |l: &str| l.trim_start().starts_with('#');
    let is_goal = |l: &str| heading(l) && matches!(l.trim().trim_start_matches('#').trim().trim_end_matches(':').to_lowercase().as_str(), "goal" | "goals" | "project goal");
    let body: Vec<&str> = if text.lines().any(is_goal) { text.lines().skip_while(|l| !is_goal(l)).skip(1).take_while(|l| !heading(l)).collect() } else { text.lines().filter(|l| !heading(l)).collect() };
    let para: Vec<&str> = body.into_iter().map(str::trim).skip_while(|l| l.is_empty() || l.starts_with("<!--")).take_while(|l| !l.is_empty())
        .map(|l| l.trim_start_matches(['-', '*', '+', ' '])).collect();
    flat(&para.join(" ").replace("**", "").replace('`', ""), 160)
}

/// A file's time and size when it was read (none: no file), and the goal it gave.
type Intent = (Option<(std::time::SystemTime, u64)>, String);
/// What an intent file said when it was last read, by its project's root: the file is read again only when its time or size changes.
#[derive(Default)]
pub struct Intents {
    map: Mutex<HashMap<String, Intent>>,
    /// when the roots were last looked at (ms); a turn inside `FRESH_MS` of it reads the cache and touches no disk
    checked: AtomicU64,
    #[cfg(test)] pub reads: std::sync::atomic::AtomicUsize,
}
const FRESH_MS: u64 = 30_000;
/// The longest a turn waits for a look at the roots; a slow disk goes on in the background and the turn takes what was cached.
const WAIT: std::time::Duration = std::time::Duration::from_millis(250);
const READ_MAX: u64 = 16 * 1024;
/// Read a regular intent file without following symlinks or blocking on FIFOs (at most `READ_MAX` bytes).
fn read_intent_file(path: &std::path::Path) -> Option<String> {
    use std::io::Read;
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)] {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let f = opts.open(path).ok()?;
    if !f.metadata().ok().is_some_and(|m| m.is_file()) { return None }
    let mut raw = Vec::new();
    let _ = f.take(READ_MAX).read_to_end(&mut raw);
    Some(String::from_utf8_lossy(&raw).into_owned())
}

impl Intents {
    pub fn goal(&self, root: &str) -> String { self.map.lock().unwrap().get(root).map(|i| i.1.clone()).unwrap_or_default() }
    /// Look at every root's intent file (one `symlink_metadata` stat each; symlinks and non-regular files are ignored) and read the ones that
    /// changed with `O_NOFOLLOW | O_NONBLOCK`, at most `READ_MAX` bytes. Blocking: `refresh` runs it on the blocking pool.
    pub fn scan(&self, roots: &[String]) { self.scan_some(roots, true) }
    fn scan_some(&self, roots: &[String], prune: bool) {
        for root in roots.iter().filter(|r| !r.is_empty()) {
            let path = std::path::Path::new(root).join(".backplane").join("intent.md");
            let stamp = std::fs::symlink_metadata(&path).ok().filter(|m| m.file_type().is_file()).map(|m| (m.modified().unwrap_or(std::time::UNIX_EPOCH), m.len()));
            if self.map.lock().unwrap().get(root).is_some_and(|i| i.0 == stamp) { continue }
            let mut text = String::new();
            if stamp.is_some() {
                #[cfg(test)] self.reads.fetch_add(1, Ordering::SeqCst);
                if let Some(s) = read_intent_file(&path) { text = s; }
            }
            self.map.lock().unwrap().insert(root.clone(), (stamp, goal_of(&text)));
        }
        if prune {
            let live: std::collections::HashSet<&str> = roots.iter().map(String::as_str).collect();
            self.map.lock().unwrap().retain(|k, _| live.contains(k.as_str()));
        }
    }
    /// Bring the cache up to date when it is older than `FRESH_MS`: one look at a time, off the runtime's threads, waited for at most `WAIT`.
    /// Within `FRESH_MS`, known roots touch no disk; a brand-new root not yet in the cache is scanned immediately so new projects do not lag.
    pub async fn refresh(self: &Arc<Self>, roots: Vec<String>, now_ms: u64) {
        let last = self.checked.load(Ordering::SeqCst);
        if last != 0 && now_ms.saturating_sub(last) < FRESH_MS {
            let unseen: Vec<String> = { let g = self.map.lock().unwrap(); roots.into_iter().filter(|r| !r.is_empty() && !g.contains_key(r)).collect() };
            if unseen.is_empty() { return }
            let me = self.clone();
            let _ = tokio::time::timeout(WAIT, tokio::task::spawn_blocking(move || me.scan_some(&unseen, false))).await;
            return
        }
        if self.checked.compare_exchange(last, now_ms.max(1), Ordering::SeqCst, Ordering::SeqCst).is_err() { return }
        let me = self.clone();
        let _ = tokio::time::timeout(WAIT, tokio::task::spawn_blocking(move || me.scan(&roots))).await;
    }
}

/// The project a tool's word names: its id, else its name (any case) when one project has it, else its folder.
pub fn find(w: &World, word: &str) -> Result<String, String> {
    let word = word.trim();
    if word.is_empty() { return Err("name the project (project_list)".into()) }
    let live = || w.projects.iter().filter(|(_, p)| !p.2);
    if live().any(|(id, _)| id == word) { return Ok(word.to_string()) }
    let named: Vec<&String> = live().filter(|(_, p)| p.0.to_lowercase() == word.to_lowercase() || p.1 == word).map(|(id, _)| id).collect();
    match named.as_slice() { [id] => Ok((*id).clone()), [] => Err("no such project (project_list)".into()), _ => Err(format!("{} projects are named that: use the id (project_list)", named.len())) }
}
fn row_json(id: &str, name: &str, folder: &str, st: Option<&ProjectState>) -> Value {
    let mut o = Map::new();
    o.insert("id".into(), json!(id)); o.insert("name".into(), json!(name)); o.insert("folder".into(), json!(folder));
    if let Some(st) = st { st.json_into(&mut o) }
    Value::Object(o)
}
/// project_list: every project as `{id, name, folder}`, which is all a plain call gets, as it always was; with `state`, also the state fields
/// each project has (projstate `json_into`).
pub fn list_json(w: &World, state: bool) -> Value { Value::Array(w.projects.iter().filter(|(_, p)| !p.2).map(|(id, p)| row_json(id, &p.0, &p.1, w.project_state.get(id).filter(|_| state))).collect()) }

/// A turn of `th` ended: the line it leaves on its project, when the thread is a project's own work (no bot's thread, no mail run), the timestamp
/// is not older than the state held, and the line is new. Decided inside the mailroom's step (`after_steps`), from what that step already read;
/// the event names `last_state` only.
pub fn noted(w: &World, f: &Facts, th: &str, state: &str, now: u64) -> Option<Value> {
    if state != "completed" && state != "failed" { return None }
    let t = f.threads.get(th)?;
    if w.projects.get(&t.project).is_none_or(|p| p.2) || w.is_bot_thread(th) || w.run_is(th) || crate::state::is_mail_run_id(th) { return None }
    let (reply, error) = f.last.get(th).map(|l| (l.0.as_str(), l.1.as_str())).unwrap_or_default();
    let line = turn_line(&t.title, state, reply, error);
    if w.project_state.get(&t.project).is_some_and(|s| s.last_state == line || now < s.last_state_at) { return None }
    Some(noted_ev(&t.project, &line, now))
}

fn hub_registry() -> &'static Mutex<HashMap<usize, Weak<Bots>>> {
    static REG: OnceLock<Mutex<HashMap<usize, Weak<Bots>>>> = OnceLock::new();
    REG.get_or_init(|| Mutex::new(HashMap::new()))
}
pub(crate) fn register_hub(hub: &Arc<crate::hub::Hub>, bots: &Arc<Bots>) {
    let mut g = hub_registry().lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|_, w| w.strong_count() > 0);
    g.insert(Arc::as_ptr(hub) as usize, Arc::downgrade(bots));
}
fn bots_for(hub: &Arc<crate::hub::Hub>) -> Option<Arc<Bots>> {
    let mut g = hub_registry().lock().unwrap_or_else(|e| e.into_inner());
    let key = Arc::as_ptr(hub) as usize;
    let found = g.get(&key).and_then(Weak::upgrade);
    if found.is_none() { g.remove(&key); }
    found
}

/// Read project standing (`ProjectState` + cached `.backplane/intent.md` goal fallback) for `status_api.rs`, without ever leaking filesystem paths
/// or raw transcripts. Uses live `Bots` when registered, or folds `ProjectStateSet` lines from `hub.store` on standalone hubs.
pub(crate) async fn status_meta_for(hub: &Arc<crate::hub::Hub>, ids: &[String]) -> HashMap<String, (ProjectState, String)> {
    if ids.is_empty() { return HashMap::new() }
    if let Some(bots) = bots_for(hub) {
        let rows: Vec<(String, String, ProjectState)> = {
            let w = bots.world_read().await;
            ids.iter().filter_map(|id| {
                let p = w.projects.get(id).filter(|p| !p.2)?;
                Some((id.clone(), p.1.clone(), w.project_state.get(id).cloned().unwrap_or_default()))
            }).collect()
        };
        bots.intents.refresh(rows.iter().map(|r| r.1.clone()).collect(), crate::hub::now_ms()).await;
        return rows.into_iter().map(|(id, root, st)| {
            let goal = if st.goal.is_empty() { bots.intents.goal(&root) } else { st.goal.clone() };
            (id, (st, goal))
        }).collect();
    }
    let want: std::collections::HashSet<&str> = ids.iter().map(String::as_str).collect();
    let mut states: HashMap<String, ProjectState> = ids.iter().map(|id| (id.clone(), ProjectState::default())).collect();
    if let Ok(lines) = hub.store.range(0, hub.store.len()) {
        for line in lines {
            if crate::session::event_type(&line) != Some(EVENT) { continue }
            if let Ok(e) = serde_json::from_str::<Value>(&line) {
                if let Some(id) = e.get("id").and_then(Value::as_str) {
                    if want.contains(id) { states.entry(id.to_string()).or_default().apply(&e); }
                }
            }
        }
    }
    states.into_iter().map(|(id, st)| { let g = st.goal.clone(); (id, (st, g)) }).collect()
}

fn enriched_row_json(id: &str, name: &str, folder: &str, st: &ProjectState, intent_goal: &str, last_active: u64, running: usize) -> Value {
    let mut o = Map::new();
    o.insert("id".into(), json!(id)); o.insert("name".into(), json!(name)); o.insert("folder".into(), json!(folder));
    o.insert("disposition".into(), json!(st.disposition()));
    let goal = if st.goal.is_empty() { intent_goal } else { st.goal.as_str() };
    if !goal.is_empty() { o.insert("goal".into(), json!(goal)); }
    if !st.next_action.is_empty() { o.insert("next_action".into(), json!(&st.next_action)); }
    if !st.last_state.is_empty() { o.insert("last_state".into(), json!(&st.last_state)); }
    if st.last_state_at > 0 { o.insert("last_state_at".into(), json!(st.last_state_at)); }
    o.insert("last_active".into(), json!(last_active));
    if running > 0 { o.insert("running".into(), json!(running)); }
    Value::Object(o)
}

impl Bots {
    async fn project_activity(&self, ps: &[(String, String, String, ProjectState)]) -> HashMap<String, (u64, usize)> {
        let mut act: HashMap<String, (u64, usize)> = ps.iter().map(|p| (p.0.clone(), (0, 0))).collect();
        let m = self.hub.model().await;
        for t in m.threads.values().filter(|t| !t.deleted) {
            if let Some(a) = act.get_mut(t.project.as_str()) {
                a.0 = a.0.max(t.activity);
                if t.turn == "running" { a.1 += 1 }
            }
        }
        act
    }
    /// `bots.projects` (RPC): when `state` is false and `disposition` is empty, answers the exact legacy `{id, name, folder}`
    /// array; otherwise returns enriched rows with `disposition`, `last_active`, `running`, `next_action`, `last_state`/`last_state_at`, and `goal`
    /// (falling back to cached `.backplane/intent.md`), optionally filtered by `disposition`.
    pub(crate) async fn projects_json(&self, state: bool, disposition: &str) -> Result<Value, String> {
        let filter = disposition.trim().to_lowercase();
        if !filter.is_empty() && !DISPOSITIONS.contains(&filter.as_str()) {
            return Err(format!("disposition is one of: {}", DISPOSITIONS.join(", ")));
        }
        let enriched = state || !filter.is_empty();
        let ps: Vec<(String, String, String, ProjectState)> = {
            let w = self.world_read().await;
            if !enriched { return Ok(list_json(&w, false)) }
            w.projects.iter().filter(|(_, p)| !p.2).map(|(id, p)| (id.clone(), p.0.clone(), p.1.clone(), w.project_state.get(id).cloned().unwrap_or_default())).collect()
        };
        if ps.is_empty() { return Ok(Value::Array(vec![])) }
        let act = self.project_activity(&ps).await;
        self.intents.refresh(ps.iter().map(|p| p.2.clone()).collect(), crate::hub::now_ms()).await;
        let mut out = Vec::with_capacity(ps.len());
        for (id, name, root, st) in &ps {
            if !filter.is_empty() && st.disposition() != filter { continue }
            let (last_active, running) = act.get(id).copied().unwrap_or_default();
            out.push(enriched_row_json(id, name, root, st, &self.intents.goal(root), last_active.max(st.last_state_at), running));
        }
        Ok(Value::Array(out))
    }
    /// Keep the historical RPC shape separate from the agent tool. The compact
    /// list leads with running and priority projects, then recent activity.
    pub(crate) async fn project_list(&self, all: bool, disposition: &str) -> Result<Value, String> {
        let Value::Array(mut rows) = self.projects_json(true, disposition).await? else { unreachable!() };
        for row in &mut rows {
            row["state"] = json!(row["last_state"].as_str().unwrap_or_default());
            row["next"] = json!(row["next_action"].as_str().unwrap_or_default());
            if row["goal"].is_null() { row["goal"] = json!(""); }
            if row["running"].is_null() { row["running"] = json!(0); }
            if !all {
                for key in ["goal", "next", "state"] { row[key] = json!(flat(row[key].as_str().unwrap_or_default(), 110)); }
                for key in ["next_action", "last_state", "last_state_at"] { row.as_object_mut().unwrap().remove(key); }
            }
        }
        if !all {
            rows.sort_by_key(|r| (r["running"] == 0, DISPOSITIONS.iter().position(|d| r["disposition"] == *d),
                std::cmp::Reverse(r["last_active"].as_u64())));
            rows.truncate(20);
        }
        Ok(Value::Array(rows))
    }
    /// The index for a turn starting now. The world is read and let go, then the model; the intent files are behind `Intents`.
    pub(crate) async fn project_index(&self, now: u64) -> String {
        let ps: Vec<(String, String, String, ProjectState)> = {
            let w = self.world_read().await;
            w.projects.iter().filter(|(_, p)| !p.2).map(|(id, p)| (id.clone(), p.0.clone(), p.1.clone(), w.project_state.get(id).cloned().unwrap_or_default())).collect()
        };
        if ps.is_empty() { return String::new() }
        let act = self.project_activity(&ps).await;
        self.intents.refresh(ps.iter().map(|p| p.2.clone()).collect(), crate::hub::now_ms()).await;
        let rows: Vec<Row> = ps.iter().map(|(id, name, root, state)| { let (last_active, running) = act.get(id).copied().unwrap_or_default();
            Row { id: id.clone(), name: name.clone(), state: state.clone(), intent_goal: self.intents.goal(root), last_active: last_active.max(state.last_state_at), running } }).collect();
        render(&rows, now, BUDGET)
    }
    /// project_state_set (the tool, and `bots.project_state` for the person's clients): the caller holds `tx_lock()`. Answers the project's row as it is now.
    pub(crate) async fn project_state_set(&self, by: &str, a: &Value, now: u64) -> Result<Value, String> {
        let (ev, row) = {
            let w = self.world_read().await;
            let id = find(&w, a.get("project").and_then(Value::as_str).unwrap_or(""))?;
            let ev = set_ev(&id, a, by, now)?;
            let mut st = w.project_state.get(&id).cloned().unwrap_or_default(); st.apply(&ev);
            let p = &w.projects[&id];
            (ev, row_json(&id, &p.0, &p.1, Some(&st)))
        };
        self.hub.commit_many(&[ev]).await.map_err(|e| format!("{e:#}"))?;
        Ok(row)
    }
}

