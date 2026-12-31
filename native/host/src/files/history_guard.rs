//! A project may have been replaced while the hub was asleep. Ask about objects,
//! never the inode, branch name or remote. All linked checkouts share them.
use crate::hub::Hub;
use super::reach;
use serde_json::{json, Value};
use std::sync::Arc;

pub fn setting(key: &str, value: &str) -> Value {
    json!({"$":"SettingSet","key":key,"value":value,"at":crate::commands::now_s()})
}
pub fn history(project: &str) -> String { format!("git.history.{project}") }
fn pending(th: &str) -> String { format!("git.confirm.{th}") }

pub async fn notice(hub: &Hub, th: &str) -> Option<String> {
    hub.setting(&pending(th)).await.filter(|v| !v.is_empty())
}

// The first base can survive an amended local tip and collected snapshot refs.
pub fn remember(pair: &str, previous: &str) -> String {
    let base = previous.split_whitespace().last().or_else(|| pair.split_whitespace().last()).unwrap_or("");
    format!("{} {base}", pair.trim())
}

fn oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Debug, PartialEq)]
enum Answer { Known(Option<String>), Absent, Other(String) }

async fn probe(root: &str, known: &str) -> Option<Answer> {
    let ids: Vec<_> = known.split_whitespace().collect();
    if ids.is_empty() || ids.len() > 3 || !ids.iter().all(|id| oid(id)) { return None }
    let input = format!("{}\nHEAD\n", ids.join("\n"));
    let read = super::git::spawn_in("git", &["cat-file", "--batch-check=%(objectname) %(objecttype)"], root,
        &[("LC_ALL","C"), ("GIT_NO_LAZY_FETCH","1"), ("GIT_ALLOW_PROTOCOL","")], true, false, Some(input.as_bytes()));
    let r = tokio::time::timeout(std::time::Duration::from_secs(2), read).await.ok()?;
    if r.code != 0 {
        return (r.code == 128 && r.err.starts_with("fatal: not a git repository (or any")).then_some(Answer::Absent)
    }
    if !r.err.is_empty() { return None }
    let mut rows = r.out.lines();
    let mut present = None;
    let mut last = false;
    for id in ids {
        let (name, kind) = rows.next()?.split_once(' ')?;
        if name != id { return None }
        last = match kind { "commit" => true, "missing" => false, _ => return None };
        if last { present = Some(id); }
    }
    if let Some(id) = present { return Some(Answer::Known((!last).then(|| id.to_owned()))) }
    match rows.next()?.split_once(' ')? {
        ("HEAD","missing") => Some(Answer::Absent),
        (head,"commit") if oid(head) => Some(Answer::Other(head.into())),
        _ => None,
    }
}

/// A direct send can confirm only the notice already present when the person
/// pressed Send, for this thread, old history, path and replacement HEAD.
pub async fn check(hub: &Arc<Hub>, th: &str, confirm: Option<&str>) -> Result<(), String> {
    if crate::copy::on() || th.contains('~') { return Ok(()) }
    let (project, root) = {
        let m = hub.model().await;
        let Some(t) = m.threads.get(th) else { return Ok(()) };
        let Some(p) = m.projects.get(&t.project) else { return Ok(()) };
        if p.removed || t.project.contains('~') || !std::path::Path::new(&p.root).is_absolute() { return Ok(()) }
        (t.project.clone(), p.root.clone())
    };
    verify(hub, &project, &root, Some(th), confirm).await
}

pub async fn verify(hub: &Arc<Hub>, project: &str, root: &str, th: Option<&str>, confirm: Option<&str>) -> Result<(), String> {
    let key = history(project);
    let Some(old) = hub.setting(&key).await.filter(|s| !s.is_empty()) else { return Ok(()) };
    if !matches!(reach::ask_for(root, reach::SOON).await, Ok(true)) { return Ok(()) }
    let (dir, ids) = (root.to_string(), old.clone());
    let result = reach::apart(root, move || async move { probe(&dir, &ids).await }).await;
    let (head, reason) = match result.ok().flatten() {
        None => return Ok(()),
        Some(Answer::Known(replacement)) => {
            if let Some(t) = th {
                if let Some(id) = replacement {
                    // The original base was collected. Keep an ID Git still knows.
                    let _ = hub.commit(&setting(&key, &id)).await;
                }
                if notice(hub,t).await.is_some() { let _ = hub.commit(&setting(&pending(t), "")).await; }
            }
            return Ok(())
        }
        Some(Answer::Absent) => (String::new(), format!("{root} has no Git history any more. Is the drive connected?")),
        Some(Answer::Other(head)) => (head, format!("{root} has a different Git history."))
    };
    let Some(t) = th else { return Err(reason) };
    let ticket = json!([project,root,old,head]).to_string();
    let current = notice(hub,t).await;
    if current.as_deref() != Some(&ticket) {
        hub.commit(&setting(&pending(t), &ticket)).await.map_err(|e| e.to_string())?;
    } else if confirm == Some(&ticket) {
        hub.commit_many(&[setting(&key, &head), setting(&pending(t), "")]).await.map_err(|e| e.to_string())?;
        return Ok(())
    }
    Err(format!("{reason} If this is the right folder, send a message again to confirm."))
}

/// The agent may have started Git over. A cut turn has no surviving start
/// record, and an absent drive or an inconclusive probe never grants consent.
pub async fn finished(hub: &Hub, th: &str, (project, root, old): &(String, String, String)) {
    if !matches!(reach::ask_for(root, reach::SOON).await, Ok(true)) { return }
    let (dir, ids) = (root.clone(), old.clone());
    let next = match reach::apart(root, move || async move { probe(&dir, &ids).await }).await {
        Ok(Some(Answer::Other(head))) => head,
        Ok(Some(Answer::Absent)) => String::new(),
        _ => return,
    };
    {
        let m = hub.model().await;
        if !m.threads.get(th).is_some_and(|t| !t.deleted && t.project == *project)
            || !m.projects.get(project).is_some_and(|p| !p.removed && p.root == *root) { return }
    }
    let key = history(project);
    if hub.setting(&key).await.as_ref() == Some(old) {
        let _ = hub.commit(&setting(&key, &next)).await;
    }
}
