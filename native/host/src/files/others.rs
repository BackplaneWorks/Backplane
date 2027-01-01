//! A turn owns a thread, not a checkout. Git's top (not its common directory)
//! distinguishes linked worktrees and joins projects in the same checkout.
use super::{git, reach};
use crate::hub::Hub;
use std::{collections::HashMap, sync::{Arc, LazyLock, Mutex}, time::Instant};

tokio::task_local! { pub static PERSON: bool; }

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Writer { pub id: String, pub title: String }

async fn top(dir: &str) -> Option<String> {
    let d = dir.to_owned();
    tokio::time::timeout(reach::SOON, reach::apart(dir, move || async move {
        git::dirs_of(&d).await.ok().flatten().map(|d| d.real_top)
    })).await.ok()?.ok()?
}

enum Since { Running, Line(u32), Time(u64) }

async fn writers(hub: &Arc<Hub>, th: &str, cwd: &str, since: Since) -> Vec<Writer> {
    let mut dirs = HashMap::<String, Vec<(Writer,u32)>>::new();
    {
        let m = hub.model().await;
        let add = |id: &String| {
            if id == th || id.contains('~') { return }
            let Some(t) = m.threads.get(id) else { return };
            if t.deleted || t.project.contains('~') { return }
            let Some(p) = m.projects.get(&t.project).filter(|p| !p.removed) else { return };
            let running = t.turn == "running";
            if !running && matches!(since, Since::Running) { return }
            if !running && (t.turn_seq == 0 || matches!(since, Since::Line(n) if t.turn_seq <= n)) { return }
            let dir = if t.worktree.is_empty() { &p.root } else { &t.worktree };
            let title = if t.title.is_empty() { id } else { &t.title };
            dirs.entry(dir.clone()).or_default().push((Writer{id:id.clone(),title:title.clone()},if running {0} else {t.turn_seq}));
        };
        if matches!(since, Since::Running) { m.active_turns.iter().for_each(add) }
        else { m.threads.keys().for_each(add) }
    }
    if dirs.is_empty() { return vec![] }
    let Some(root) = top(cwd).await else { return vec![] };
    let mut found = vec![];
    // Keep the answers we already have even when an unrelated drive sleeps.
    let until = tokio::time::Instant::now() + reach::SOON;
    for (dir, group) in dirs {
        let mut matches = dir == cwd || dir == root;
        for (w,seq) in group {
            if let Since::Time(at) = since {
                if seq > 0 && !hub.store.get(seq as usize-1).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
                    .and_then(|e| e["at"].as_u64()).is_some_and(|t| t >= at) { continue }
            }
            if !matches {
                if tokio::time::timeout_at(until, top(&dir)).await.ok().flatten().as_ref() != Some(&root) { break }
                matches = true;
            }
            found.push(w);
        }
    }
    found.sort();
    found
}

pub async fn active(hub: &Arc<Hub>, th: &str, cwd: &str) -> Vec<Writer> {
    writers(hub,th,cwd,Since::Running).await
}

pub fn names(writers: &[Writer]) -> String {
    let mut shown = writers.iter().take(3).map(|w| format!("'{}'", w.title.replace(['\r','\n'], " "))).collect::<Vec<_>>().join(", ");
    if writers.len() > 3 { shown.push_str(&format!(" and {} more", writers.len()-3)) }
    shown
}

type Offers = HashMap<(std::path::PathBuf,String), (String,u64,bool,Vec<Writer>,Instant)>;
static OFFERS: LazyLock<Mutex<Offers>> = LazyLock::new(Default::default);

pub async fn before(hub: &Arc<Hub>, th: &str, cwd: &str, turn: u64, revert: bool, person: bool) -> Result<(),String> {
    let others = active(hub,th,cwd).await;
    let key = (hub.cfg.home.clone(),th.to_owned());
    let message = {
        let mut offers = OFFERS.lock().unwrap_or_else(|e|e.into_inner());
        offers.retain(|_,v| v.4.elapsed().as_secs() < 60);
        if others.is_empty() { offers.remove(&key); return Ok(()) }
        if person {
            if offers.remove(&key).is_some_and(|v| v.0==cwd && v.1==turn && v.2==revert && v.3==others) { return Ok(()) }
            offers.insert(key,(cwd.to_owned(),turn,revert,others.clone(),Instant::now()));
        }
        let (verb,whose,them) = if others.len()==1 {("is","its","it")} else {("are","their","them")};
        let retry = if revert { "do the same again".to_string() } else { format!("send /restore {turn} in this thread") };
        format!("{} {verb} working in this folder, and {whose} changes would be put back too. Stop {them} first, or {retry} within a minute to go on.", names(&others))
    };
    super::note(hub,th,"warn",&message).await;
    Err(message)
}

// The checkpoint is a fresh Git commit. A snapshot can reuse an old HEAD,
// so date that one by its activity in the thread instead.
pub fn after(hub: &Arc<Hub>, th: &str, cwd: &str, turn: u64, saved: Option<&str>) {
    let (hub, th, cwd, saved) = (hub.clone(), th.to_owned(), cwd.to_owned(), saved.map(str::to_owned));
    tokio::spawn(async move {
        let (since,what) = if let Some(commit) = saved {
            let point = snapshot_line(&hub,&th,Some(turn)).await;
            let Some(seq) = point else { return };
            (Since::Line(seq),format!("to before turn {turn}. To recover a file from immediately before this restore, run git restore --source={commit} --worktree -- <file> from the project root."))
        } else {
            let r = git::run_ro(&cwd,&["show","-s","--format=%ct",&git::checkpoint_ref(&th,turn)]).await;
            let Ok(at) = r.out.trim().parse() else { return };
            (Since::Time(at),format!("to the end of turn {turn}."))
        };
        let title = hub.model().await.threads.get(&th).map(|t|t.title.clone()).unwrap_or_else(||th.clone());
        for w in writers(&hub,&th,&cwd,since).await {
            super::note(&hub,&w.id,"info",&format!("'{title}' put the project back {what}")).await;
        }
    });
}

async fn snapshot_line(hub: &Arc<Hub>, th: &str, turn: Option<u64>) -> Option<u32> {
    let entries = hub.model().await.own_ents_snap(th);
    let store = hub.clone();
    reach::blocking(move || entries.read().iter().rev().find_map(|ent| {
        let line = store.store.get(ent.seq as usize-1).ok()?;
        if !line.contains("before turn ") { return None }
        let e: serde_json::Value = serde_json::from_str(&line).ok()?;
        let snap = crate::present::thread::snap_line(e["summary"].as_str()?)?;
        (e["kind"]=="git" && turn.is_none_or(|n| snap.turn==n)).then_some(ent.seq)
    })).await
}

pub async fn unfinished(hub: &Arc<Hub>, th: &str, cwd: &str, action: &str) -> String {
    if !matches!(action, "commit" | "commit_push" | "commit_push_pr") { return String::new() }
    let other = active(hub, th, cwd).await;
    if other.is_empty() { return String::new() }
    format!(" This commit may include unfinished changes from {}.", names(&other))
}

// Keep the single owner trailer for git log --format='%(trailers:key=Backplane-Thread,valueonly)'.
pub async fn design(hub: &Arc<Hub>, th: &str, cwd: &str, why: &str, mut body: String) -> String {
    let since = if why == "turn" { snapshot_line(hub, th, None).await } else { None };
    let other = writers(hub, th, cwd, since.map_or(Since::Running, Since::Line)).await;
    if !other.is_empty() {
        if let Some(at) = body.rfind("\n\nBackplane-Thread:") {
            body.insert_str(at, &format!("\n\nAlso working in this folder: {}.", names(&other)));
        }
    }
    body
}

pub async fn context(hub: &Arc<Hub>, th: &str, mut tasks: String) -> String {
    let Some(dir) = super::root_of(hub,th).await else { return tasks };
    let other = active(hub,th,&dir.to_string_lossy()).await;
    if !other.is_empty() {
        if !tasks.is_empty() { tasks.push_str("\n\n") }
        let verb = if other.len()==1 { "is" } else { "are" };
        tasks.push_str(&format!("{} {verb} working here, do not overwrite files you have not read again just before writing.", names(&other)));
    }
    tasks
}
