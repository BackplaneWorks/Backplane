//! Settling a thread stops everything it owns, through the paths that already stop each thing (the tools' own cancels), so none of it can report back and
//! start the thread again: watched work and its run/lock rows (work_cancel), locks it holds or waits for, delegated tasks (task_cancel), the threads it
//! launched (interrupt, unreported), and its wake subscriptions (wake_cancel). The running turn and the agent process (with its background shells) are
//! stopped by the caller (commands/mod.rs `plan.stop`, or `tool_settle`). The same is done for what those threads own in turn.
use super::{bg, Agents};
use serde_json::json;
use std::{collections::HashSet, sync::Arc};

impl Agents {
    /// Everything `th` owns, and what its tasks and launched threads own, stops. Call it after ThreadSettled is logged: a settled thread files the reports that
    /// the stopping causes (agents/mailroom.rs) instead of starting a turn for them.
    pub async fn settle_work(self: &Arc<Self>, th: &str) { self.owned_ends(th, true).await }
    /// The same for a deleted thread, once ThreadDeleted is logged (it is told nothing, so nothing starts it). The threads it launched are the person's own and go on.
    pub async fn delete_work(self: &Arc<Self>, th: &str) { self.owned_ends(th, false).await }
    async fn owned_ends(self: &Arc<Self>, th: &str, launched: bool) {
        if crate::copy::on() { return }
        let (mut todo, mut seen) = (vec![th.to_string()], HashSet::new());
        while let Some(t) = todo.pop() {
            if !seen.insert(t.clone()) { continue }
            todo.extend(self.stop_owned(&t, launched).await);
        }
    }
    /// One thread's own work; the threads it handed work to are returned.
    async fn stop_owned(self: &Arc<Self>, th: &str, with_launched: bool) -> Vec<String> {
        // wakes first: nothing it waited for may fire into it while the rest stops
        for set in self.tool_sets() {
            if !set.owns("wake_list") { continue }
            let (_, l) = set.call(th, "wake_list", &json!({})).await;
            for id in l["wakes"].as_array().into_iter().flatten().filter_map(|w| w["id"].as_str()) { let _ = set.call(th, "wake_cancel", &json!({"id":id})).await; }
        }
        // watched work (commands, pids, files, queued behind a lock)
        for l in self.rows_of(th).await.iter().filter(|l| bg::alive(l)) { let _ = self.tool_work_cancel(th, &json!({"id":bg::field(l, 0)})).await; }
        self.locks_drop(th).await;
        // delegated tasks, and the threads it launched
        let (tasks, launched): (Vec<(String, String)>, Vec<String>) = { let w = self.world().await;
            (w.tasks.iter().filter(|(_, k)| k.parent == th && !k.terminal()).map(|(i, k)| (i.clone(), k.child.clone())).collect(),
             w.launched.iter().filter(|(c, (by, _))| with_launched && by == th && w.threads.get(*c).map_or(false, |t| !t.archived && !t.deleted)).map(|(c, _)| c.clone()).collect()) };
        let mut kids = vec![];
        for (id, child) in tasks { let _ = self.tool_task_cancel(th, &json!({"taskId":id})).await; kids.push(child) }
        for c in launched {
            if self.world().await.running(&c) {
                self.stopped_by.lock().unwrap().insert(c.clone(), th.to_string()); // the launcher is not told
                let r = self.interrupt(&c).await; if let Some(m) = self.mailroom() { m.stopping(&c).await }
                if r.is_err() { self.stopped_by.lock().unwrap().remove(&c); }
            }
            kids.push(c);
        }
        kids
    }
    /// Remove project, before it is logged: its swarms, every turn and every agent process of its threads stop, a bot's and a swarm's too.
    pub async fn project_stop(self: &Arc<Self>, project: &str) {
        if crate::copy::on() { return }
        self.removing.lock().unwrap().insert(project.to_string()); // the end of one thread's turn must not start another's; `project_end` lets go
        if let Some(m) = self.mailroom() { m.project_gone(project).await }
        self.project_agents(project).await
    }
    async fn project_agents(self: &Arc<Self>, project: &str) {
        let up: HashSet<String> = self.actors.lock().unwrap().keys().cloned().collect();
        let ths: Vec<(String, bool)> = { let w = self.world().await; let asks: HashSet<&String> = w.asks.values().map(|a| &a.thread).collect();
            w.threads.iter().filter(|(th, t)| t.project == project && (t.turn == "running" || up.contains(*th) || asks.contains(th))).map(|(th, t)| (th.clone(), t.turn == "running")).collect() };
        // side by side: one agent that takes long to end does not hold up the others
        let all: Vec<_> = ths.into_iter().map(|(th, running)| { let me = self.clone(); tokio::spawn(async move {
            if running { let _ = me.interrupt(&th).await; if let Some(m) = me.mailroom() { m.stopping(&th).await } }
            let _ = me.stop(&th).await;
        }) }).collect();
        for a in all { let _ = a.await; }
    }
    /// Once ProjectRemoved is logged (from then on the hub starts nothing in them by itself, `T.off`): a turn that began meanwhile stops, and what its threads
    /// own ends. A thread of another project that one of them launched goes on. Also called when that could not be saved: the project is still there, and works again.
    pub async fn project_end(self: &Arc<Self>, project: &str) {
        if crate::copy::on() { return }
        let removed = self.world().await.projects.get(project).is_some_and(|p| p.1);
        self.removing.lock().unwrap().remove(project); if !removed { return }
        self.project_agents(project).await; crate::settings::driver::rest_waits(self, super::now_s()).await;
        let ths: Vec<String> = { let w = self.world().await; let held: HashSet<&String> = w.watch_nonempty.keys().chain(w.tasks.values().filter(|k| !k.terminal()).map(|k| &k.parent)).collect();
            w.threads.iter().filter(|(th, t)| t.project == project && (held.contains(th) || !t.settled && !t.archived && !t.deleted)).map(|(th, _)| th.clone()).collect() };
        for th in ths { self.delete_work(&th).await }
    }
    /// Its project was removed and the person has not taken the thread up since: the hub starts nothing in it by itself (`T.off`).
    pub(crate) async fn rests(&self, th: &str) -> bool { self.world().await.threads.get(th).is_some_and(|t| t.off) }
    /// A hub that ended between Delete, manual Settle or Remove project and the end of what the thread owned: this start finishes it. First, before `recover` carries a cut turn on, the
    /// tasks that thread had delegated and that were still at work.
    pub(super) async fn left_tasks(self: &Arc<Self>) {
        if crate::copy::on() { return }
        let now = super::now_s();
        let ev: Vec<_> = { let w = self.world().await; let gone = |th: &str| w.threads.get(th).is_some_and(|t| t.deleted || t.off || t.manual_settle);
            w.tasks.iter().filter(|(_, k)| !k.terminal() && gone(&k.parent) && w.running(&k.child)).flat_map(|(id, k)| [
                json!({"$":"TaskStateSet","task":id,"state":"cancelled","summary":"cancelled by the parent","at":now}), json!({"$":"TurnChanged","thread":k.child,"state":"interrupted","at":now})]).collect() };
        if !ev.is_empty() { self.commit_events(ev).await }
    }
    /// Then its commands, which `work_rearm` has just taken up again, and before a lock is given to one that still waits.
    pub(super) async fn left_work(self: &Arc<Self>) {
        if crate::copy::on() { return }
        let left: Vec<String> = { let w = self.world().await; w.watch_nonempty.iter().filter(|(th, rows)| w.threads.get(*th).is_some_and(|t| t.deleted || t.off || t.manual_settle) && bg::lines(rows).iter().any(|l| bg::alive(l))).map(|(th, _)| th.clone()).collect() };
        for th in left { self.delete_work(&th).await }
    }
}
