//! What the Mechanical tab lists and opens on, kept with the project: `<main checkout>/.backplane/mech-tab.json`
//! `{"main": "mech/a.sc", "show": [...], "hide": [...], "only": false}`, paths from the project's root. An agent changes it with the tool
//! `mech_tab`, a person with the + and - of the picker and Project Home (`mech.tab`): one list, for every thread, window and worktree.
//! It goes over `.backplane.json`'s `mech` and `mechShow`, which stay the project's own defaults. It is this machine's: git does not see it.
use crate::{agents::{mcp::ToolSet, Agents}, api::Fut, files::kicad::canonical::main_of, hub::Hub, present::viewer};
use serde_json::{json, Value};
use std::{path::{Component, Path, PathBuf}, sync::{atomic::{AtomicU64, Ordering::Relaxed}, Arc, Mutex, Weak}};

pub const NAME: &str = "mech_tab";
const MOST: usize = 128;
const FILE: &str = ".backplane/mech-tab.json";
/// Never the whole `.backplane/`: a project may track its notes there. Any depth: the project may be a folder of the repository.
const IGNORE: &str = "**/.backplane/mech-tab.json";

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Tab { pub main: String, pub show: Vec<String>, pub hide: Vec<String>, pub only: bool }

fn plain(p: &str) -> bool { !p.is_empty() && p.len() <= 1024 && viewer::is_model(p) && Path::new(p).components().all(|c| matches!(c, Component::Normal(_))) }
fn file(root: &str) -> PathBuf { Path::new(&main_of(root)).join(FILE) }

impl Tab {
    fn is_empty(&self) -> bool { *self == Tab::default() }
    fn clean(mut self) -> Tab {
        if !plain(&self.main) { self.main.clear() }
        for v in [&mut self.show, &mut self.hide] { let mut seen = std::collections::HashSet::new(); v.retain(|p| plain(p) && seen.insert(p.clone())); v.truncate(MOST) }
        self
    }
    fn put(&mut self, p: &str) { self.hide.retain(|x| x != p); if !self.show.iter().any(|x| x == p) { self.show.push(p.into()) } }
    fn away(&mut self, p: &str) { self.show.retain(|x| x != p); if self.main == p { self.main.clear() } if !self.hide.iter().any(|x| x == p) { self.hide.push(p.into()) } }
}
/// The project's list; None while nobody has made one.
pub fn read(root: &str) -> Option<Tab> {
    if root.is_empty() { return None }
    let f = file(root);
    if !std::fs::symlink_metadata(&f).is_ok_and(|m| m.is_file() && m.len() <= 1 << 20) { return None }
    serde_json::from_slice::<Tab>(&crate::plat::read_file(f).ok()?).ok().map(Tab::clean).filter(|t| !t.is_empty())
}
/// `.backplane.json` as it reads with the project's list over it: `mech` and `mechShow` changed, `mechHide` and `mechOnly` added.
pub fn over(root: &str, mut config: Value) -> Value {
    let Some(t) = read(root) else { return config };
    if !config.is_object() { config = json!({}) }
    let own = config["mech"].as_str().unwrap_or("").to_string();
    let main = if !t.main.is_empty() { t.main.clone() } else if t.only || t.hide.contains(&own) { String::new() } else { own };
    let mut show: Vec<String> = if t.only { vec![] } else { config["mechShow"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|p| !t.hide.iter().any(|h| h == p)).map(str::to_string).collect() };
    for p in t.show { if !show.contains(&p) { show.push(p) } }
    config["mech"] = json!(main); config["mechShow"] = json!(show); config["mechHide"] = json!(t.hide); config["mechOnly"] = json!(t.only);
    config
}
/// Whether the list leaves `rel`, which nobody picked, as the one to open on.
pub fn keeps(root: &str, rel: &str) -> bool {
    read(root).is_none_or(|t| (t.main.is_empty() || t.main == rel) && !t.hide.iter().any(|h| h == rel) && (!t.only || t.main == rel || t.show.iter().any(|s| s == rel)))
}
/// Listed files that the catalog does not know (outside its folders), while they are there and in the project.
pub fn extras(root: &str, known: impl Fn(&str) -> bool) -> Vec<String> {
    let Some(t) = read(root) else { return vec![] };
    let mut out: Vec<String> = vec![];
    for p in std::iter::once(&t.main).chain(&t.show) { if !p.is_empty() && !known(p) && !out.contains(p) && inside(root, p) { out.push(p.clone()) } }
    out
}
/// The file is there, and no link leads it out of the project.
fn inside(root: &str, rel: &str) -> bool {
    let (Ok(r), Ok(p)) = (Path::new(root).canonicalize(), Path::new(root).join(rel).canonicalize()) else { return false };
    p.is_file() && p.starts_with(r)
}

/// Moves with every change made here, so a picture drawn from the list before is not used again.
static GEN: AtomicU64 = AtomicU64::new(1);
pub fn generation() -> u64 { GEN.load(Relaxed) }
/// One change at a time: two agents that each add a model both have it listed.
static ONE: Mutex<()> = Mutex::new(());
fn change(root: &str, f: impl FnOnce(&mut Tab)) -> Result<Tab, String> {
    if crate::copy::on() { return Err(crate::copy::HOME_ONLY.into()) }
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let was = read(root).unwrap_or_default();
    let mut t = was.clone(); f(&mut t); let t = t.clean();
    if t == was { return Ok(t) }
    let to = file(root);
    let r = if t.is_empty() { std::fs::remove_file(&to) } else {
        std::fs::create_dir_all(to.parent().unwrap()).and_then(|()| crate::files::syncsafe::write_atomic(&to, &serde_json::to_vec_pretty(&t).unwrap_or_default()))
    };
    r.map_err(|e| format!("{} could not be written: {e}", to.display()))?;
    GEN.fetch_add(1, Relaxed);
    Ok(t)
}
async fn changed(hub: &Arc<Hub>, root: &str, f: impl FnOnce(&mut Tab) + Send + 'static) -> Result<Tab, String> {
    let main = main_of(root);
    let g = crate::files::git::run_ro(&main, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).await;
    let (r, common) = (root.to_string(), (g.code == 0).then(|| g.out.trim().to_string()).filter(|c| !c.is_empty()));
    let t = tokio::task::spawn_blocking(move || {
        // (git showing one untracked file is no reason to refuse the change)
        if let Some(c) = common { let _ = crate::files::syncsafe::keep_line_out_of_git(Path::new(&c), IGNORE); }
        change(&r, f)
    }).await.map_err(|e| e.to_string())??;
    hub.bump_views();
    Ok(t)
}

/// What is listed though nobody chose it (a project's only models, with no assembly): it stays when something is added or taken off.
fn implied(root: &str) -> Vec<String> {
    let m = viewer::mech_json(root, "", &viewer::parts_of(root, "", ""), "");
    m["parts"].as_array().into_iter().flatten().filter(|r| r["onShelf"] == true && r["role"] != "assembly").filter_map(|r| r["value"].as_str().map(str::to_string)).collect()
}

/// `mech.tab` {thread or project, op, path}: the person's + and - (`show`, `hide`). `carry` {map: {path: shown}}: what a window kept for
/// itself before the project had the list; it never changes what is decided here already.
pub async fn person(hub: &Arc<Hub>, p: &Value) -> Result<Value, String> {
    let g = |k: &str| p[k].as_str().unwrap_or("").to_string();
    let root = if g("project").is_empty() { crate::files::root_of(hub, &g("thread")).await.map(|r| r.to_string_lossy().into_owned()) }
        else { hub.model().await.projects.get(&g("project")).filter(|x| !x.removed).map(|x| x.root.clone()) }.ok_or("That project is not on this hub.")?;
    let root = crate::files::reach::design_root(&root).await.map_err(|s| s.to_string())?;
    let (op, path) = (g("op"), viewer::rel_in(&root, &g("path")));
    match op.as_str() {
        "show" | "hide" => {
            if !plain(&path) { return Err("That is not a CAD file of this project.".into()) }
            if op == "show" && !inside(&root, &path) { return Err(format!("{path} is not in this project now.")) }
            let r = root.clone();
            changed(hub, &root, move |t| { for p in implied(&r) { t.put(&p) } if op == "show" { t.put(&path) } else { t.away(&path) } }).await?;
        }
        "carry" => {
            let m: Vec<(String, bool)> = p["map"].as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_bool()?))).collect();
            changed(hub, &root, move |t| if !t.only { for (k, on) in m { if t.main != k && !t.show.contains(&k) && !t.hide.contains(&k) { if on { t.show.push(k) } else { t.hide.push(k) } } } }).await?;
        }
        _ => return Err("op is show, hide or carry".into()),
    }
    Ok(json!({"ok": true}))
}

pub struct Tools(Weak<Agents>);
pub fn register(ag: &Arc<Agents>) { ag.add_tools(Arc::new(Tools(Arc::downgrade(ag)))) }
pub(crate) fn def() -> Value { json!({"name": NAME,
    "description": "Control the Mechanical tab: which models it lists, which one it opens on, and what is on show now. The list is kept with the project, for every thread and after restarts. list says what is there. show adds models, hide takes them off, set makes the tab exactly these (the first is the main one), main sets the model it opens on, reset goes back to the project's defaults. No file is created, moved or deleted. Set asked: true when the person asked to see it: the model then comes on screen and stays there. Without it the list changes and the person's view does not. The answer says what they see. Use this, not .backplane.json.",
    "inputSchema": {"type": "object", "properties": {
        "action": {"type": "string", "enum": ["list", "show", "hide", "set", "main", "reset"]},
        "paths": {"type": "array", "items": {"type": "string"}, "description": "CAD files of the project (.sc, .step, .stl, .glb ...), from its root or absolute. Needed for show, hide, set and main (one)."},
        "asked": {"type": "boolean", "description": "The person asked to see this now. Never set it for work you finished on your own."}},
        "required": ["action"]}}) }

/// `raw` as the project's tab names it, or why it cannot be listed. `cwd`: the thread's own folder, maybe a worktree of the project.
fn named(root: &str, cwd: &str, raw: &str, gone_ok: bool) -> Result<(String, String), String> {
    let raw = raw.trim();
    if !viewer::is_model(raw) { return Err(format!("{raw} is not a CAD or 3D file.")) }
    let (r, p) = (main_of(root), main_of(raw));
    let rel = viewer::rel_in(&r, p.strip_prefix("./").unwrap_or(&p)).replace('\\', "/");
    if !plain(&rel) { return Err(format!("{raw} is not in this project ({root}).")) }
    if gone_ok { return Ok((rel, String::new())) }
    let own = (!cwd.is_empty() && cwd != root).then(|| Path::new(cwd).join(&rel)).filter(|p| p.is_file());
    if !inside(root, &rel) {
        return Err(match own {
            Some(o) => format!("The Mechanical tab shows the project's main checkout, and {rel} is only in this thread's worktree. Copy {} to {} and try again.", o.display(), Path::new(root).join(&rel).display()),
            None => format!("There is no {rel} in {root}."),
        })
    }
    let differs = own.is_some_and(|o| std::fs::read(o).ok() != std::fs::read(Path::new(root).join(&rel)).ok());
    Ok((rel.clone(), if differs { format!("{rel} in this thread's worktree differs from the main checkout's, which is the one shown.") } else { String::new() }))
}

/// The tab as an agent reads it.
fn picture(root: &str, thread: &str) -> Value {
    let ps = viewer::parts_of(root, thread, "");
    let m = viewer::mech_json(root, thread, &ps, "");
    let t = read(root).unwrap_or_default();
    let when = |p: &str| std::fs::metadata(Path::new(root).join(p)).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    let mut others: Vec<(u64, Value)> = vec![]; let mut shown = vec![];
    for r in m["parts"].as_array().into_iter().flatten() {
        let p = r["value"].as_str().unwrap_or("");
        if r["onShelf"] == true { shown.push(json!({"path": p, "kind": r["kind"]})) } else { let at = when(p); others.push((at, json!({"path": p, "kind": r["kind"], "modified": at, "hidden": t.hide.iter().any(|h| h == p)}))) }
    }
    others.sort_by(|a, b| b.0.cmp(&a.0));
    let n = others.len();
    json!({"main": m["rel"], "shown": shown, "others": others.into_iter().take(40).map(|x| x.1).collect::<Vec<_>>(), "others_total": n, "root": root})
}

impl Tools {
    async fn run(&self, thread: &str, a: &Value) -> Result<Value, String> {
        let ag = self.0.upgrade().ok_or("The hub is stopping.")?; let hub = ag.hub.clone();
        let cwd = ag.world().await.cwd(thread);
        if cwd.is_empty() { return Err("This thread has no project folder.".into()) }
        let root = crate::files::reach::design_root(&cwd).await.map_err(|s| s.to_string())?;
        let action = a["action"].as_str().unwrap_or("").to_string();
        let raws: Vec<String> = a["paths"].as_array().into_iter().flatten().chain(std::iter::once(&a["path"])).filter_map(Value::as_str).filter(|p| !p.trim().is_empty()).map(str::to_string).collect();
        if raws.len() > MOST { return Err(format!("At most {MOST} models at once.")) }
        if !matches!(action.as_str(), "list" | "show" | "hide" | "set" | "main" | "reset") { return Err("action is list, show, hide, set, main or reset".into()) }
        if raws.is_empty() && !matches!(action.as_str(), "list" | "reset") { return Err(format!("{action} needs paths")) }
        if action == "main" && raws.len() != 1 { return Err("main takes one path".into()) }
        let (r, c, gone_ok) = (root.clone(), cwd.clone(), action == "hide");
        let names = tokio::task::spawn_blocking(move || raws.iter().map(|p| named(&r, &c, p, gone_ok)).collect::<Result<Vec<_>, _>>()).await.map_err(|e| e.to_string())??;
        let notes: Vec<String> = names.iter().filter(|n| !n.1.is_empty()).map(|n| n.1.clone()).collect();
        let paths: Vec<String> = names.into_iter().map(|n| n.0).collect();
        if action != "list" {
            let (act, ps, r) = (action.clone(), paths.clone(), root.clone());
            changed(&hub, &root, move |t| { if matches!(act.as_str(), "show" | "hide" | "main") { for p in implied(&r) { t.put(&p) } } match act.as_str() {
                "show" => for p in &ps { t.put(p) },
                "hide" => for p in &ps { t.away(p) },
                "set" => *t = Tab { main: ps[0].clone(), show: ps, hide: vec![], only: true },
                "main" => { t.put(&ps[0]); t.main = ps[0].clone() }
                _ => *t = Tab::default(),
            } }).await?;
        }
        let (r, th) = (root.clone(), thread.to_string());
        let mut out = tokio::task::spawn_blocking(move || picture(&r, &th)).await.map_err(|e| e.to_string())?;
        // what comes on screen: the first one named; the main one where the model on show was taken off
        let asked = a["asked"] == true;
        let on_show = |v: &Value| if v["open"] == "mech" || v["kind"] == "mech" { v["part"].as_str().map(|p| viewer::rel_in(&root, p)).unwrap_or_default() } else { String::new() };
        let now = on_show(&crate::files::kicad::watch::viewer_state(thread).1);
        let to = match action.as_str() { "show" | "set" | "main" => paths.first().cloned(), "hide" if paths.contains(&now) => out["main"].as_str().filter(|p| !p.is_empty() && !paths.iter().any(|x| x == p)).map(str::to_string), "reset" | "list" if asked => out["main"].as_str().filter(|p| !p.is_empty()).map(str::to_string), _ => None };
        let at_thread = hub.desks.live(&hub).iter().any(|(_, l)| l.thread == thread);
        out["person_sees"] = json!(match to.filter(|_| asked) {
            Some(p) => {
                let (ok, v) = ag.viewer_show_as(thread, &Path::new(&root).join(&p).to_string_lossy(), "mech", true, true, true).await;
                if !ok { return Err(format!("The list is changed, but {p} did not open: {}", v["error"].as_str().unwrap_or("no reason given"))) }
                if v["settled"] == true { format!("{p} is on screen now") } else if hub.desks.live(&hub).is_empty() { format!("no Backplane window is open; {p} is what the tab opens on in this thread when they come back to it") } else if !at_thread { format!("they are in another thread; {p} is on screen when they come back to this one") } else { format!("{p} was sent to their window, which has not said yet that it shows it") }
            }
            None if now.is_empty() => "the Mechanical tab is not on screen".to_string(),
            None => format!("{now} is on screen, unchanged"),
        });
        if !notes.is_empty() { out["notes"] = json!(notes) }
        Ok(out)
    }
}
impl ToolSet for Tools {
    fn list(&self, _thread: &str) -> Vec<Value> { vec![def()] }
    fn owns(&self, name: &str) -> bool { name == NAME }
    fn call<'a>(&'a self, thread: &'a str, _name: &'a str, a: &'a Value) -> Fut<'a, (bool, Value)> {
        Box::pin(async move { match self.run(thread, a).await { Ok(v) => (true, v), Err(e) => (false, json!({"error": e})) } })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{present::viewer as v, session::patch, state::State};

    fn project(name: &str, files: &[&str]) -> (crate::plat::tmp::TempDir, String) {
        let d = crate::plat::tmp::dir(name);
        for f in files { let p = d.join(f); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, "x").unwrap(); }
        let r = d.to_string_lossy().into_owned(); (d, r)
    }
    fn shelf(root: &str) -> Vec<String> {
        v::mech_json(root, "t", &v::parts_of(root, "t", ""), "")["parts"].as_array().unwrap().iter().filter(|r| r["onShelf"] == true).map(|r| r["value"].as_str().unwrap().to_string()).collect()
    }
    fn opens(root: &str) -> String { v::mech_json(root, "t", &v::parts_of(root, "t", ""), "")["rel"].as_str().unwrap().to_string() }

    #[test] fn the_list_goes_over_the_projects_defaults_and_outlives_the_process() {
        let (d, r) = project("mech-tab", &["mech/a.step", "mech/b.step", "mech/c.step", "vendor/x.step"]);
        std::fs::write(d.join(".backplane.json"), r#"{"mech":"mech/b.step","mechShow":["mech/c.step"],"project":"p"}"#).unwrap();
        assert_eq!((opens(&r), shelf(&r)), ("mech/b.step".into(), vec!["mech/b.step".into(), "mech/c.step".into()]));
        change(&r, |t| { t.away("mech/b.step"); t.put("vendor/x.step") }).unwrap();
        assert_ne!(opens(&r), "mech/b.step"); assert_eq!(shelf(&r), ["mech/c.step", "vendor/x.step"]);
        change(&r, |t| { t.put("mech/b.step"); t.main = "vendor/x.step".into() }).unwrap();
        assert_eq!((opens(&r), v::mech_primary(&r)), ("vendor/x.step".into(), "vendor/x.step".into()));
        // exactly these
        change(&r, |t| *t = Tab { main: "mech/a.step".into(), show: vec!["mech/a.step".into()], hide: vec![], only: true }).unwrap();
        assert_eq!((opens(&r), shelf(&r)), ("mech/a.step".into(), vec!["mech/a.step".into()]));
        // the person still opens any other file, and it is no part of the list
        assert_eq!(v::mech_json(&r, "t", &v::parts_of(&r, "t", "mech/c.step"), "mech/c.step")["rel"], "mech/c.step"); assert_eq!(shelf(&r), ["mech/a.step"]);
        // on disk, beside the project's own file, which nobody wrote; back to its defaults, nothing is left
        assert_eq!(read(&r).unwrap().show, ["mech/a.step"]); assert!(std::fs::read_to_string(d.join(".backplane.json")).unwrap().contains("mechShow"));
        change(&r, |t| *t = Tab::default()).unwrap(); assert!(!file(&r).exists()); assert_eq!(opens(&r), "mech/b.step");
    }
    #[test] fn a_list_that_somebody_else_wrote_names_only_files_of_the_project() {
        let (d, r) = project("mech-tab-bad", &["mech/a.step"]); std::fs::create_dir_all(d.join(".backplane")).unwrap();
        std::fs::write(file(&r), r#"{"main":"/etc/x.step","show":["../out.step","mech/a.step","mech/a.step","notes.md","mech/gone.step"],"hide":["../a.step"]}"#).unwrap();
        assert_eq!(read(&r).unwrap(), Tab { main: String::new(), show: vec!["mech/a.step".into(), "mech/gone.step".into()], hide: vec![], only: false });
        assert_eq!(shelf(&r), ["mech/a.step"], "one that is not there is not listed");
        std::fs::write(file(&r), "{").unwrap(); assert_eq!(read(&r), None);
    }
    #[test] fn a_worktrees_file_is_the_main_checkouts_and_one_only_there_says_so() {
        let (d, r) = project("mech-tab-wt", &["mech/a.step", ".backplane/worktrees/w/mech/a.step", ".backplane/worktrees/w/mech/new.step"]);
        let wt = d.join(".backplane/worktrees/w").to_string_lossy().into_owned();
        assert_eq!(named(&r, &wt, &format!("{wt}/mech/a.step"), false), Ok(("mech/a.step".into(), String::new())));
        assert_eq!(named(&r, &wt, "./mech/a.step", false).unwrap().0, "mech/a.step");
        std::fs::write(format!("{wt}/mech/a.step"), "y").unwrap(); assert!(named(&r, &wt, "mech/a.step", false).unwrap().1.contains("differs"));
        assert!(named(&r, &wt, "mech/new.step", false).unwrap_err().contains("only in this thread's worktree"));
        for bad in ["mech/none.step", "/etc/x.step", "../x.step", "notes.md"] { assert!(named(&r, &wt, bad, false).is_err(), "{bad}") }
        assert!(named(&r, &wt, "mech/none.step", true).is_ok(), "a file that is gone can be taken off");
        assert_eq!(file(&wt), file(&r), "one list for the project and its worktrees");
    }

    fn thread(root: &str) -> State {
        let mut st = State::new();
        st.apply_line(&json!({"$":"ProjectCreated","id":"p","title":"P","root":root,"at":1}).to_string());
        st.apply_line(&json!({"$":"ThreadCreated","id":"t","project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}).to_string());
        st
    }
    struct Win { st: State, s: Value }
    impl Win {
        fn new(root: &str) -> Win { Win { st: thread(root), s: json!({"sel":"t","rid":1,"drafts":{},"panel":false,"info":{}}) } }
        fn view(&mut self, k: &str) { let o = v::view_action(&self.st, "h", &self.s, k).unwrap(); patch::merge(&mut self.s, &o.patch); }
        fn pick(&mut self, p: &str) { let o = v::mech_action(&self.st, "h", &self.s, p, false).unwrap(); patch::merge(&mut self.s, &o.patch); }
        fn part(&self) -> String { self.s["drafts"]["@mech.part:t"].as_str().unwrap_or("").to_string() }
        fn shows(&self) -> String { let t = json!({}); v::viewer_json(&self.st, &t, &self.s).unwrap()["mech"]["rel"].as_str().unwrap().to_string() }
    }
    #[test] fn the_model_on_show_changes_only_when_somebody_picks() {
        let (d, r) = project("mech-stay", &["mech/b.step"]); let mut w = Win::new(&r);
        w.view("mech"); assert_eq!((w.part(), w.shows()), ("mech/b.step".into(), "mech/b.step".into()));
        // a file that would be the default now does not take its place, on the page or on the next press
        std::fs::write(d.join("mech/a-assembly.step"), "x").unwrap(); crate::solidcraft::catalog::forget(&r);
        assert_eq!(opens(&r), "mech/a-assembly.step"); assert_eq!(w.shows(), "mech/b.step");
        w.view("board"); w.view("mech"); assert_eq!(w.shows(), "mech/b.step");
        // its file briefly away: the page says so and stays
        std::fs::remove_file(d.join("mech/b.step")).unwrap(); crate::solidcraft::catalog::forget(&r);
        assert_eq!((w.part(), w.shows()), ("mech/b.step".into(), "mech/b.step".into()));
        let page = v::mech_json(&r, "t", &v::parts_of(&r, "t", "mech/b.step"), "mech/b.step"); assert!(page["err"].as_str().unwrap().contains("not there now"), "{page}");
        std::fs::write(d.join("mech/b.step"), "x").unwrap(); crate::solidcraft::catalog::forget(&r); assert_eq!(w.shows(), "mech/b.step");
        // the project's list names a main one: a thread where nobody picked opens on it, at the next press and not before
        std::fs::write(d.join("mech/c.step"), "x").unwrap(); crate::solidcraft::catalog::forget(&r); change(&r, |t| t.main = "mech/c.step".into()).unwrap();
        assert_eq!(w.shows(), "mech/b.step"); w.view("board"); w.view("mech"); assert_eq!(w.shows(), "mech/c.step");
        // what the person picked stays theirs, also a model that the list leaves out
        change(&r, |t| t.away("mech/b.step")).unwrap(); w.pick("mech/b.step"); w.view("board"); w.view("mech"); assert_eq!(w.shows(), "mech/b.step");
        // a board opened from Files is no reason to forget it
        std::fs::write(d.join("u.kicad_pcb"), "()").unwrap(); w.view("mech\tmech/c.step"); w.view("schematic"); w.view("mech"); assert_eq!(w.shows(), "mech/c.step");
    }
    #[test] fn an_unasked_show_waits_behind_what_the_person_looks_at() {
        let r = "/p"; let on = |s: Value| v::show_waits("mech", "/p/mech/new.step", r, &s);
        let model = json!({"open":"mech","part":"mech/a.step"});
        assert_eq!(on(model.clone()).as_deref(), Some("mech/a.step"));
        assert!(on(json!({"open":"board","key":"0|/p|"})).is_some());
        for free in [Value::Null, json!({"open":""}), json!({"open":"mech","part":""}), json!({"open":"mech","part":"mech/new.step"})] { assert_eq!(on(free.clone()), None, "{free}") }
        // nor does a saved board or a page of the browser take a model's place; pages change among themselves as before
        assert!(v::show_waits("", "/p/a.kicad_pcb", r, &model).is_some()); assert!(v::show_waits("browser", "", r, &model).is_some());
        assert_eq!(v::show_waits("", "/p/a.kicad_pcb", r, &json!({"open":"schematic"})), None);
        // tiles
        assert!(on(json!({"open":"board","tiles":["board\t","mech\tmech/a.step"]})).is_some()); assert_eq!(on(json!({"open":"board","tiles":["board\t","mech\tmech/new.step"]})), None);
    }
}
