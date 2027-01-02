//! Validate before changing the project. Git's repair can take time, so
//! neither the folder lookup nor the repair holds the commands fold.
use crate::{files::{git, history_guard}, hub::Hub};
use serde_json::{json, Value};
use std::{path::Path, sync::Arc};

const BUSY: &str = "Wait for the running turn in this project to finish before moving its folder.";

pub(super) async fn target(hub: &Arc<Hub>, p: &Value) -> Result<Value,String> {
    let project = p["project"].as_str().unwrap_or("");
    let path = p["path"].as_str().unwrap_or("").trim();
    if !crate::plat::fs::is_abs(path) { return Err("Choose the project's full folder path.".into()) }
    if project == "scratch" || project.contains('~') { return Err("Move this project on its own computer.".into()) }
    let dir = super::fs::resolve(path).await.map_err(|e| e["error"].as_str().unwrap_or("Project folder is unavailable.").to_string())?;
    let old = {
        let m = hub.model().await;
        // A turn keeps its original working directory through its final checkpoint.
        if m.active_turns.iter().any(|id| m.threads.get(id).is_some_and(|t| t.project == project && t.turn == "running")) {
            return Err(BUSY.into())
        }
        m.projects.get(project).filter(|pr| !pr.removed).ok_or("Choose an existing project.")?.root.clone()
    };
    if !crate::files::reach::ask(&dir).await.map_err(|e| e.to_string())? { return Err("Project folder is unavailable.".into()) }
    let accepted = history_guard::verify(hub, project, &dir, None, None).await?;
    Ok(json!({"project":project,"path":dir,"previous":old,"accepted":accepted}))
}

pub(super) fn validate(f: &super::fold::Fold, p: &Value) -> Result<(),String> {
    let project = p["project"].as_str().unwrap();
    let dir = Path::new(p["path"].as_str().unwrap());
    // The folder and Git history checks above can take time. Check again under the fold lock.
    if f.threads.values().any(|t| !t.deleted && t.project == project && t.turn == "running") {
        return Err(BUSY.into())
    }
    let old = p["previous"].as_str().unwrap();
    if !f.projects.get(project).is_some_and(|pr| !pr.removed && pr.root == old) {
        return Err("The project changed. Choose its folder again.".into())
    }
    if let Some((_, pr)) = f.projects.iter().find(|(id,pr)| id.as_str()!=project && !pr.removed && Path::new(&pr.root)==dir) {
        return Err(format!("That folder already belongs to the project {}.", pr.title))
    }
    if dir.components().collect::<Vec<_>>().windows(2).any(|w| w[0].as_os_str()==".backplane" && w[1].as_os_str()=="worktrees")
        || f.threads.values().any(|t| t.project==project && !t.worktree.is_empty() && dir.starts_with(&t.worktree)) {
        return Err("Choose the project folder outside its thread worktrees.".into())
    }
    Ok(())
}

pub(super) async fn repair(hub: &Arc<Hub>, p: &Value, events: &[Value], reply: &mut Value) {
    let dir = p["path"].as_str().unwrap();
    let mut paths = Vec::new();
    {
        let m = hub.model().await;
        for e in events.iter().filter(|e| e["$"]=="WorktreeSet") {
            let (Some(th), Some(wt)) = (e["id"].as_str(), e["worktree"].as_str()) else { continue };
            if let Some(t) = m.threads.get(th).filter(|t| !t.deleted) {
                paths.push((th,wt,t.title.clone()));
            }
        }
    }
    if paths.is_empty() { return }
    let mut args = vec!["worktree","repair","--"];
    args.extend(paths.iter().map(|(_,wt,_)| *wt));
    // Git can repair some links and fail others. Check both directions even
    // when it exits successfully (an absent worktree can be skipped).
    let _ = git::run(dir, &args).await;
    let mut failed = Vec::new();
    let mut names = Vec::new();
    for (th,wt,title) in paths {
        if connected(Path::new(wt)).await { continue }
        failed.push(th);
        names.push(if title.is_empty() { th.to_string() } else { title });
    }
    if !failed.is_empty() {
        reply["result"] = json!({"unrepaired":failed,"warning":format!("The project moved. Git worktree links still need repair for these threads: {}.",names.join(", "))});
    }
}

async fn connected(wt: &Path) -> bool {
    let dot = wt.join(".git");
    let Ok(link) = tokio::fs::read_to_string(&dot).await else { return false };
    let Some(target) = link.trim_end().strip_prefix("gitdir: ") else { return false };
    let admin = wt.join(target);
    let Ok(back) = tokio::fs::read_to_string(admin.join("gitdir")).await else { return false };
    let Ok(actual) = tokio::fs::canonicalize(admin.join(back.trim_end())).await else { return false };
    tokio::fs::canonicalize(dot).await.is_ok_and(|expected| expected == actual)
}
