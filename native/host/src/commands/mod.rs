//! Thread, project and queue requests: `thread.*`, `project.*` and `queue.*` from src/core/hub's `Hub.request.k`
//! (and `Hub.nav`), as pure planners over the log fold (fold.rs) that return the events hub logs and the reply it
//! sends; the handler commits them with `Hub::commit_many` and acknowledges after that returns. Field order is the codec's
//!, so a log either hub wrote reads in the other.
pub mod fold;
pub mod give;
pub mod handoff;
pub mod key;
pub mod plan;
pub mod actions;
pub mod fs;
pub mod reorder;
pub mod home;
pub mod seam;
pub mod clone;
pub mod worktree;
mod relocate;
mod carry;
pub mod fetch;
pub mod merge;
pub mod quiet;
#[cfg(test)]
mod tests;

use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Value};
use std::sync::Arc;

pub use plan::{plan, Ctx, Line};

pub fn start(hub: Arc<Hub>) { start_with(hub, None) }
/// `seam`: the agents module to call instead of the process-wide one (tests that run a real one).
pub fn start_with(hub: Arc<Hub>, seam: Option<Arc<dyn seam::Seam>>) {
    let fold = {
        let f = Arc::new(tokio::sync::Mutex::new(fold::Fold::load(&hub.store)));
        let f2 = f.clone();
        crate::ckpt::register(move |store| {
            let target = store.len();
            if !crate::ckpt::due("commands", target) { return }
            if fold::Fold::advance_checkpoint(store, target) { return }
            // Cold fallback: no valid `ckpt/commands.json` on disk yet; sync, clone, and save off-lock.
            let snap = {
                let mut g = f2.blocking_lock();
                let _ = g.sync_to(store, target);
                if crate::ckpt::due("commands", g.seen_lines()) { Some(g.clone()) } else { None }
            };
            if let Some(s) = snap { s.save_snapshot(store); }
        });
        f
    };
    hub.register_ticker(Arc::new(merge::MergeTicker { fold: fold.clone(), seen: Default::default(), not_in: Default::default(), quiet: Default::default() }));
    // catch the fold up now, off the request path: the first command (a new thread) must not fold the whole log while the person waits
    { let (fold, hub) = (fold.clone(), hub.clone()); tokio::task::spawn_blocking(move || { let _ = fold.blocking_lock().sync(&hub.store); }); }
    hub.register_rpc(Arc::new(Commands { fold, seam, turns: Default::default(), giving: Default::default() }));
    clone::install(&hub);
}

pub fn now_s() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

struct Commands { fold: Arc<tokio::sync::Mutex<fold::Fold>>, seam: Option<Arc<dyn seam::Seam>>,
    /// one command at a time for each thread, also while its agent is stopped and `fold` is free for all others
    turns: std::sync::Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// queued messages (thread, id) being given to their agent: still in the queue until their turn is logged, and no longer the person's to edit or send again
    giving: std::sync::Mutex<std::collections::HashSet<(String, String)>> }
/// One of `giving`, until this is dropped (the request may be, too).
struct Giving<'a>(&'a Commands, (String, String));
impl Drop for Giving<'_> { fn drop(&mut self) { self.0.giving.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.1); } }

impl Commands { fn agents(&self) -> Option<Arc<dyn seam::Seam>> { self.seam.clone().or_else(seam::current) } }
impl Commands {
    /// The turn of the thread a request names (`<provider>|<..>|<thread>` for an account's). Taken before `fold`, never while it is held.
    async fn turn_of(&self, p: &Value) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        let th = p["thread"].as_str().unwrap_or(""); let th = th.rsplit('|').next().unwrap_or(th); if th.is_empty() { return None }
        let m = { let mut g = self.turns.lock().unwrap_or_else(|e| e.into_inner()); g.retain(|_, m| Arc::strong_count(m) > 1); g.entry(th.to_string()).or_default().clone() };
        Some(m.lock_owned().await)
    }
}
/// What a plan reads besides the log. Set anew each time `fold` is taken: another request has set its own meanwhile (two would share an id).
fn ready(f: &mut fold::Fold, hub: &Arc<Hub>) {
    f.default_agent = crate::settings::models::live().then(|| crate::settings::models::default_now(f.setting("agent.provider"), f.setting("accounts.inventory")));
    f.chats_root = hub.cfg.home.join("chats").to_string_lossy().into_owned();
    f.alloc = Some(hub.alloc_n(4) as usize); // p<at>-<n>, t<at>-<n+1>, g<at>-<n+3>: a number no other request shares
}

impl Commands {
    /// The agent did not take what `queue.steer` (`taken`: the message) or `queue.resume` (`unheld`) gave it: the message never left the queue, and the hold is set
    /// again. Returns what the person is told. Nothing starts a queue by itself when a turn ends, so what waits runs only when somebody asks again. When it is not
    /// known whether the agent has the words the answer says so, and the message itself is in the timeline since it was sent.
    async fn not_taken(&self, hub: &Arc<Hub>, th: &str, why: String, taken: Option<String>, unheld: bool) -> String {
        if why == crate::agents::UNSURE {
            // (it leaves the queue when its agent takes it, so while it is there no agent has it)
            if let Some(msg) = &taken { let mut f = self.fold.lock().await; if f.sync(&hub.store).is_ok() && f.queue(th).iter().any(|x| x.0 == *msg) { return "The agent stopped before it was given this message. It still waits in the queue.".into() } }
            return if taken.is_some() { "The agent stopped just as it was given this message, so it may or may not have it. It is not in the queue any more: look at the thread before you send it again." }
                else { "The agent stopped just as it was given the waiting messages, so it may or may not have them. Look at the thread before you press Resume again." }.into()
        }
        if !unheld { return why }
        let mut f = self.fold.lock().await; let at = now_s(); let hold = format!("thread.config.hold.{th}");
        if f.sync(&hub.store).is_err() { return why }
        if f.threads.get(th).map_or(true, |t| t.deleted) { return why }
        if f.setting(&hold).is_empty() { let _ = hub.commit(&json!({"$":"SettingSet","key":hold,"value":"on","at":at})).await; }
        why
    }
    /// accounts.move_all {provider, profile, epoch, default?}: every thread of that agent onto one account (the person's bulk action, when an account ran out
    /// under many threads at once). Each thread goes through accounts.select as if the person picked it in its own menu: its session is kept per account, what
    /// the account missed is handed over, and the pick is the person's. A thread with a turn running is left as it is and named (select refuses it too);
    /// `default` also makes the account the default for new threads.
    async fn move_all(&self, hub: &Arc<Hub>, who: &Caller, id: &Value, p: &Value) -> Value {
        use crate::settings::accounts as ac;
        let g = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let (provider, profile, epoch) = (g("provider"), g("profile"), p.get("epoch").and_then(Value::as_u64).unwrap_or(0));
        let inventory = hub.setting("accounts.inventory").await.unwrap_or_default();
        let ready = ac::supported(&provider) && ((profile.is_empty() && epoch == 0) || ac::ready(&ac::profile(&inventory, &profile), &provider, epoch));
        if !ready { return json!({"t":"reply","id":id,"ok":false,"error":"Check and reconnect this account before moving threads to it."}) }
        let target = ac::binding_show(&profile, epoch);
        let threads: Vec<String> = { let m = hub.model().await; let mut v: Vec<String> = m.threads.iter().filter(|(_, t)| t.provider == provider && !t.deleted && !t.archived).map(|(k, _)| k.clone()).collect(); v.sort(); v };
        let (mut moved, mut already, mut running, mut failed) = (0usize, 0usize, Vec::<String>::new(), Vec::<Value>::new());
        for th in threads {
            let raw = hub.setting(&ac::binding_key(&th, &provider)).await.unwrap_or_default();
            if raw == target || (raw.is_empty() && profile.is_empty()) { already += 1; continue }
            let r = self.call(hub, who, id, "accounts.select", &json!({"thread":th,"profile":profile,"epoch":epoch,"expected":raw})).await;
            let r = r.into_iter().find(|v| v["t"] == "reply").unwrap_or(Value::Null);
            if r["ok"] == true { moved += 1 }
            else if r["error"].as_str().map_or(false, |e| e.starts_with("Finish or stop")) { running.push(th) }
            else { failed.push(json!({"thread":th,"error":r["error"]})) }
        }
        if p.get("default").and_then(Value::as_bool).unwrap_or(false) {
            let d = ac::make_default(hub, id, &json!({"provider":provider,"profile":profile,"epoch":epoch})).await;
            if d["ok"] != true { return json!({"t":"reply","id":id,"ok":false,"error":d["error"],"result":{"moved":moved,"already":already,"running":running,"failed":failed}}) }
        }
        json!({"t":"reply","id":id,"ok":true,"result":{"moved":moved,"already":already,"running":running,"failed":failed}})
    }
}

impl Commands {
    /// agents.fresh (the hub's own, after a detection): every thread that no agent has ever answered (no session), is not running and is on an agent not installed here
    /// moves to the agent a new thread would get now (a machine with only Codex: onboarding's first thread was made on Claude before Codex was found).
    /// A thread an agent has answered keeps its agent: its picker says the agent is missing and offers the others. (Not "no entries": a new thread's
    /// first entry is the hub's own note on where it works.)
    async fn fresh(&self, hub: &Arc<Hub>, who: &Caller, id: &Value) -> Value {
        use crate::settings::models;
        let info: Value = serde_json::from_str(&models::info()).unwrap_or(Value::Null);
        let Some(have) = models::installed(&info) else { return json!({"t":"reply","id":id,"ok":true,"result":{"moved":0}}) };
        let (moves, to): (Vec<String>, String) = { let mut f = self.fold.lock().await; let _ = f.sync(&hub.store);
            let to = models::default_agent(f.setting("agent.provider"), &info, &models::connected(f.setting("accounts.inventory")));
            (fresh_moves(&f, &have, &to), to) };
        if !have.contains(&to.as_str()) { return json!({"t":"reply","id":id,"ok":true,"result":{"moved":0}}) }
        let mut moved = 0;
        for th in moves { if self.call(hub, who, id, "thread.provider", &json!({"thread": th, "provider": to})).await.into_iter().any(|r| r["ok"] == true) { moved += 1 } }
        if moved > 0 { eprintln!("models: {moved} new thread(s) moved to {to}, the agent installed here"); }
        json!({"t":"reply","id":id,"ok":true,"result":{"moved":moved,"to":to}})
    }
}

/// agents.fresh's threads: those on an agent not installed here that no turn has ever run on, not running, and not on `to` already.
/// Not "no session": a session is cleared by an account switch, a lost session or a fresh start, and a finished thread with none must keep
/// its agent (a detection that missed Claude once moved such threads to Codex, and going back sent the whole conversation as a handoff).
pub(crate) fn fresh_moves(f: &fold::Fold, have: &[&str], to: &str) -> Vec<String> {
    f.threads.iter().filter(|(_, t)| !t.archived && !t.deleted && !t.ran && t.session.is_empty() && t.turn != "running" && !have.contains(&t.provider.as_str()) && t.provider != to).map(|(k, _)| k.clone()).collect()
}

impl RpcHandler for Commands {
    fn methods(&self) -> &'static [&'static str] { &["bots.give", "thread.pin", "thread.unpin", "thread.settle", "thread.unsettle", "thread.archive", "thread.unarchive", "thread.rename", "thread.delete", "thread.snooze",
        "thread.reorder", "thread.detach", "thread.reparent", "thread.create", "thread.move_project", "thread.modes", "thread.planonce", "thread.effort", "thread.speed", "thread.provider", "accounts.select", "accounts.move_all", "accounts.choose", "fallback.switch", "thread.fork", "thread.back", "project.remove", "project.rename",
        "project.reorder", "project.move", "project.add", "project.new", "project.create", "project.start", "project.home", "todos.edit", "queue.edit", "queue.remove", "queue.move", "queue.steer", "queue.resume", "order.buy", "order.cancel", "fs.list", "fs.mkdir", "fs.find", "agents.fresh"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            if method == "agents.fresh" { if who.client != 0 { return vec![json!({"t":"reply","id":id,"ok":false,"error":"unknown method"})] } return vec![self.fresh(hub, who, id).await] }
            if method == "bots.give" { // made of the requests below, so it holds no lock of its own past reading the modes
                let modes = { let mut f = self.fold.lock().await; let _ = f.sync(&hub.store); f.threads.get(p["thread"].as_str().unwrap_or("")).map_or_else(Default::default, |t| (t.runtime.clone(), t.interaction.clone())) };
                return give::give(hub, who, id, p, modes).await
            }
            // one request at a time: the plan reads the fold the commit then moves on
            // the picker's folder requests (FsJob): the answer carries `result`, ok when it holds no `error`
            // a refusal says why at the top too, where every client reads a reply's reason (the result keeps it for the folder picker)
            let answer = |r: Value| { let mut x = json!({"t":"reply","id":id,"ok":r.get("error").is_none()}); if let Some(e) = r.get("error") { x["error"] = e.clone(); } x["result"] = r; vec![x] };
            let path = p.get("path").and_then(Value::as_str).unwrap_or("").to_string();
            if method == "project.home" {
                // Home.request: a project that exists and is not removed; the snapshot is read off the log's folder (the Git job "project-home")
                let root = { let m = hub.model().await; m.projects.get(p.get("project").and_then(Value::as_str).unwrap_or("")).filter(|x| !x.removed).map(|x| x.root.clone()).unwrap_or_default() };
                if root.is_empty() { return vec![json!({"t":"reply","id":id,"ok":false,"error":"Choose an existing project."})] }
                let r = home::read(&root, p).await;
                return vec![json!({"t":"reply","id":id,"ok":true,"result":r})]; // GitJob.reply(..., True, r): the error is inside the result
            }
            if method == "accounts.move_all" { if !crate::settings::accounts_hub::is_granted(who) { return vec![json!({"t":"reply","id":id,"ok":false,"error":crate::settings::accounts::GATE})] } return vec![self.move_all(hub, who, id, p).await] }
            if method == "accounts.select" && !crate::settings::accounts_hub::is_granted(who) { return vec![json!({"t":"reply","id":id,"ok":false,"error":crate::settings::accounts::GATE})] }
            // the hub's own requests: an agent's tool and the failover driver, which name who chose. A connection (client 1 and up) could say anything there, so it is never heard
            if matches!(method, "accounts.choose" | "fallback.switch") && who.client != 0 { return vec![json!({"t":"reply","id":id,"ok":false,"error":"unknown method"})] }
            let preflight_send = match method {
                "project.new" | "project.start" => !p["text"].as_str().map(str::trim).unwrap_or("").is_empty(),
                "thread.create" => p["preflightSend"] == true || !p["text"].as_str().map(str::trim).unwrap_or("").is_empty(),
                _ => false,
            };
            if who.client > 0 && preflight_send {
                if let Some(why) = crate::settings::provider_notice::send_guard(hub).await {
                    return vec![crate::settings::provider_notice::rpc_error_reply(id, why)];
                }
            }
            // a folder on a drive that does not answer is said so, before the looks below, which are made on a hub worker
            if matches!(method, "fs.list" | "fs.mkdir" | "project.add" | "project.new" | "project.create") {
                let probe = fs::win_path(&path);
                if crate::plat::fs::is_abs(&probe) {
                    if let Err(s) = crate::files::reach::ask(&probe).await { return answer(json!({"error": s.to_string()})) }
                }
            }
            let create_in: Option<String> = match method {
                "fs.list" => return answer(fs::list(&path).await),
                "fs.mkdir" => return answer(fs::mkdir(&path).await),
                "fs.find" => return answer(fs::find().await),
                "project.add" | "project.new" => {
                    // `orAdd` (setup's one field: "a folder that exists to add it, or a new path to make it"): a folder that is there is added as it is
                    let there = if method == "project.new" && p["orAdd"] == true { fs::resolve(&path).await.ok().filter(|d| fs::is_dir(d)) } else { None };
                    // `empty` (the composer's /project): a folder that is there is used when it is empty; one that holds anything is refused, saying where (`exists`), so the client can offer to add it as it is
                    let there = match there { None if method == "project.new" && p["empty"] == true => match fs::resolve(&path).await {
                        Ok(d) if fs::is_dir(&d) && fs::is_empty(&d) => Some(d),
                        Ok(d) if fs::is_dir(&d) => return answer(json!({"error": fs::not_empty(&d), "exists": d})),
                        Err(e) if e["error"].as_str().map_or(false, |m| m.starts_with("cannot open")) => return answer(json!({"error": fs::plain(e["error"].as_str().unwrap_or(""))})),
                        _ => None }, t => t };
                    let r = match there { Some(d) => Ok(d), None if method == "project.add" => fs::resolve(&path).await, None => fs::make(&path).await };
                    let r = if p["empty"] == true { r.map_err(|e| json!({"error": fs::plain(e["error"].as_str().unwrap_or(""))})) } else { r };
                    match r { Ok(d) if fs::is_dir(&d) => Some(d), Ok(d) => return answer(json!({"error": crate::plat::privacy_block(&d).unwrap_or_else(|| format!("invalid project folder: {d}"))})), Err(e) => return answer(e) }
                }
                "project.create" => Some(path.clone()),
                _ => None,
            };
            // the conversation is read before the fold is taken: a long thread must not hold up every command
            let mut entries_bounded: Option<(&str, &str)> = None; // (thread, to_provider) when switch entries were skipped or bounded
            // Serialize with the quote watcher and checkout, outside the command fold lock.
            let _cancel_guard = if method == "order.cancel" {
                Some(crate::settings::order::order_guard(&hub.cfg.home, p["thread"].as_str().unwrap_or("")).await)
            } else { None };
            let mut cx = if plan::needs_entries(method) {
                let th_raw = p["thread"].as_str().unwrap_or("");
                match method {
                    // plan::account_select caps missed at `.min(128)`
                    "accounts.select" | "accounts.choose" => {
                        let th = th_raw.rsplit('|').next().unwrap_or(th_raw);
                        entries_upto(hub, th, 128).await
                    }
                    "thread.provider" | "fallback.switch" => {
                        let to = p["provider"].as_str().unwrap_or("");
                        let (cur_provider, count) = {
                            let m = hub.model().await;
                            (m.threads.get(th_raw).map(|t| t.provider.clone()).unwrap_or_default(), m.count(th_raw))
                        };
                        entries_bounded = Some((th_raw, to));
                        if method == "thread.provider" && cur_provider == to {
                            Ctx::default()
                        } else {
                            let seen: usize = hub.setting(&format!("seen.{th_raw}.{to}")).await.and_then(|v| v.parse().ok()).unwrap_or(0);
                            if seen > 0 {
                                let missed = count.saturating_sub(seen);
                                if missed == 0 { Ctx::default() } else { entries_upto(hub, th_raw, missed.saturating_add(16)).await }
                            } else {
                                entries_for_handoff(hub, th_raw, usize::MAX).await
                            }
                        }
                    }
                    "thread.fork" | "thread.back" | "thread.move_project" => {
                        entries_for_handoff(hub, th_raw, usize::MAX).await
                    }
                    _ => entries_of(hub, th_raw).await,
                }
            }
                else if method == "order.buy" { let th = p["thread"].as_str().unwrap_or(""); let get = |k: String| async move { hub.setting(&k).await.unwrap_or_default() };
                    Ctx { buy: plan::Buy { on: get("order.enabled".into()).await != "off", buying: !get(format!("buy.{th}")).await.is_empty(), last: get(format!("buy.last.{th}")).await }, ..Default::default() } }
                else if method == "order.cancel" { let th = p["thread"].as_str().unwrap_or(""); let get = |k: String| async move { hub.setting(&k).await.unwrap_or_default() };
                    let src = get(format!("buy.{th}")).await;
                    let last = if src.is_empty() { String::new() } else { get(format!("buy.last.{src}")).await };
                    let quote = get(format!("order.quote.{th}")).await;
                    if !src.is_empty() {
                        match crate::settings::order::cancel_receipt(hub, th, &quote).await {
                            Ok(true) => return vec![json!({"t":"reply","id":id,"ok":true,"thread":th,"cancelled":false,"pending":true,"closed_asks":0})],
                            Err(error) => return vec![json!({"t":"reply","id":id,"ok":false,"error":error})],
                            Ok(false) => {}
                        }
                    }
                    Ctx { cancel_buy: plan::CancelBuy { src, last, quote }, ..Default::default() } }
                else { Ctx::default() };
            let moved;
            let p = if method == "project.move" {
                moved = match relocate::target(hub, p).await {
                    Ok(m) => m,
                    Err(error) => return vec![json!({"t":"reply","id":id,"ok":false,"error":error})],
                };
                &moved
            } else { p };
            let mine = self.turn_of(p).await;
            // thread.create with a creation key and a base (an Improvements send): the base must be a local branch of the project's repository, else the request is refused and no thread is made
            if method == "thread.create" && p["creationKey"].as_str().map_or(false, |k| !k.is_empty()) { if let Some(base) = p["base"].as_str().filter(|b| !b.is_empty()) {
                let root = { let mut f = self.fold.lock().await; let _ = f.sync(&hub.store); f.projects.get(p["project"].as_str().unwrap_or("")).filter(|x| !x.removed).map(|x| x.root.clone()).unwrap_or_default() };
                if let Err(why) = check_base(&root, base).await { return vec![json!({"t":"reply","id":id,"ok":false,"error":why})] }
            } }
            let mut f = self.fold.lock().await;
            if let Err(e) = f.sync(&hub.store) { return vec![json!({"t":"reply","id":id,"ok":false,"error":format!("{e:#}")})] }
            if let Some((th, to)) = entries_bounded {
                let from = f.threads.get(th).map(|t| t.provider.as_str()).unwrap_or("");
                if from != to {
                    let seen: usize = f.setting(&format!("seen.{th}.{to}")).parse().unwrap_or(0);
                    let count = f.count.get(th).copied().unwrap_or(0);
                    let missed = count.saturating_sub(seen);
                    let need_refetch = if seen == 0 {
                        missed > cx.total_entries()
                    } else {
                        cx.handoff.is_some() || missed > cx.entries.len()
                    };
                    if need_refetch {
                        drop(f);
                        cx = if seen == 0 {
                            entries_for_handoff(hub, th, usize::MAX).await
                        } else {
                            entries_upto(hub, th, missed).await
                        };
                        f = self.fold.lock().await;
                        if let Err(e) = f.sync(&hub.store) { return vec![json!({"t":"reply","id":id,"ok":false,"error":format!("{e:#}")})] }
                    }
                }
            }
            // On Windows, match existing live or removed projects pointing to the same on-disk folder under different letter casing
            // or separators (e.g. registered before #3052, or concurrent project.create calls), verifying true filesystem identity
            // outside `self.fold` and re-checking under the synced lock so concurrent adds/restores cannot race.
            let mut restore_case_id: Option<String> = None;
            if cfg!(windows) {
                if let Some(ref root) = create_in {
                    let raw_n = plan::norm_root(root);
                    let root_n = plan::norm_root(&fs::win_path(root));
                    let mut checked: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
                    loop {
                        let mut unchecked: Vec<String> = f.projects.values()
                            .filter_map(|x| {
                                let raw = plan::norm_root(&x.root);
                                let r = plan::norm_root(&fs::win_path(&x.root));
                                (raw != raw_n && crate::files::fm::same_case(&r, &root_n) && !checked.contains_key(&r)).then_some(r)
                            })
                            .collect();
                        unchecked.sort();
                        unchecked.dedup();
                        if unchecked.is_empty() { break }
                        drop(f);
                        let root_check = root_n.clone();
                        let Ok(results) = tokio::task::spawn_blocking(move || {
                            unchecked.into_iter().map(|r| {
                                let same = crate::files::fm::same_file_id(std::path::Path::new(&r), std::path::Path::new(&root_check));
                                (r, same)
                            }).collect::<Vec<_>>()
                        }).await else { return vec![json!({"t":"reply","id":id,"ok":false,"error":"hub stopping"})] };
                        checked.extend(results);
                        f = self.fold.lock().await;
                        if let Err(e) = f.sync(&hub.store) { return vec![json!({"t":"reply","id":id,"ok":false,"error":format!("{e:#}")})] }
                    }
                    let mut removed_id: Option<String> = None;
                    for (pid, x) in &f.projects {
                        let raw = plan::norm_root(&x.root);
                        let r = plan::norm_root(&fs::win_path(&x.root));
                        if raw != raw_n && checked.get(&r).copied() == Some(true) {
                            if !x.removed { return vec![json!({"t":"reply","id":id,"ok":false,"error":format!("already a project: {root}")})] }
                            if removed_id.is_none() { removed_id = Some(pid.clone()); }
                        }
                    }
                    restore_case_id = removed_id;
                }
            }
            ready(&mut f, hub);
            if let Some(root) = create_in {
                let mut pl = plan::project_create(&f, now_s(), id, p, &root, restore_case_id.as_deref());
                // /project's first message, and a clone's: owed from the commit that makes the thread (agents/first.rs)
                if let (true, Some(th)) = (pl.reply["ok"] == true, pl.reply["thread"].as_str()) { let first = if method == "project.new" { json!({"_first":{"pre":"np-","text":p["text"],"person":true}}) } else if who.client == 0 { p.clone() } else { Value::Null };
                    if let Some(e) = crate::agents::first::asked(&first, th, now_s()) { pl.events.push(e) } }
                if !pl.events.is_empty() && hub.commit_many(&pl.events).await.is_err() { return vec![json!({"t":"reply","id":id,"ok":false,"error":"store write failed"})] }
                if let Some((th, r, mode, src, op)) = pl.wt { let (pv, bd) = capture(&f, &th, &pl.events); worktree::spawn(hub.clone(), self.fold.clone(), th, r, mode, src, pv, bd, op) }
                // #1163: every project is a git repository, its existing work committed before any agent can change it (files/snapshot.rs);
                // in the background, so a big folder does not hold the reply (the first turn's guard makes sure of it too)
                if method != "project.create" && !crate::copy::on() { let (root2, uh) = (root.clone(), crate::plat::dirs::home().map(std::path::PathBuf::from)); let off = crate::settings::offbranch::on(&hub.setting(crate::settings::offbranch::KEY).await.unwrap_or_default()); tokio::spawn(async move { if let Ok(e) = crate::files::snapshot::ensure_repo(&root2, uh.as_deref(), off).await { let l = e.line(); if !l.is_empty() { eprintln!("projects: {root2}: {l}") } } }); }
                drop(f); drop(mine); // the first message goes to the agents module, which must not wait on this lock
                // /project's first message: the new project's first thread starts with it, as a page's Send does (its failure is the reply's)
                let first = p["text"].as_str().map(str::trim).unwrap_or("");
                if method == "project.new" && !first.is_empty() && pl.reply["ok"] == true { if let Some(th) = pl.reply["thread"].as_str() {
                    let msg = crate::agents::first::first_id("np-", th);
                    let r = match hub.rpc_for("turn.start") { Some(h) => h.call(hub, who, &json!(0), "turn.start", &json!({"thread": th, "text": first, "msg": msg})).await.into_iter().next().unwrap_or(Value::Null), None => json!({"ok": false, "error": "no agent module is running"}) };
                    if r["ok"] != true { crate::agents::first::drop_words(hub, th, &msg).await;
                        if r["errorCode"].as_str().is_some_and(|c| c == crate::settings::provider_notice::SEND_GUARD_CODE || c == crate::settings::provider_notice::SEND_GUARD_REMOTE_CODE) {
                            let mut x = json!({"t":"reply","id":id,"ok":false,"error":r["error"].as_str().unwrap_or(crate::settings::provider_notice::SEND_GUARD_ERROR),"errorCode":r["errorCode"],"thread":th});
                            if let Some(m) = r.get("machine") { x["machine"] = m.clone(); }
                            return vec![x];
                        }
                        let mut x = pl.reply.clone(); x["note"] = json!(format!("The project is made, but its first message did not go: {}", r["error"].as_str().unwrap_or("send it again"))); return vec![x]
                    }
                } }
                return vec![pl.reply];
            }
            if method.starts_with("queue.") {
                let row = (p["thread"].as_str().unwrap_or("").to_string(), p["msg"].as_str().unwrap_or("").to_string());
                if self.giving.lock().unwrap_or_else(|e| e.into_inner()).contains(&row) { return vec![json!({"t":"reply","id":id,"ok":false,"error":plan::NOT_WAITING})] }
            }
            if method == "project.move" {
                if let Err(error) = relocate::validate(&f,p) { return vec![json!({"t":"reply","id":id,"ok":false,"error":error})] }
            }
            let Some(mut pl) = plan(&f, now_s(), id, method, p, &cx) else { return vec![json!({"t":"reply","id":id,"ok":false,"error":"unknown method"})] };
            if method == "project.move" && pl.reply["ok"] == true && p["accepted"].is_object() {
                pl.events.push(p["accepted"].clone());
            }
            if method == "thread.create" && who.client == 0 { if let Some(e) = pl.reply["thread"].as_str().filter(|_| !pl.events.is_empty()).and_then(|th| crate::agents::first::asked(p, th, now_s())) { pl.events.push(e) }
                if let (Some(n), Some(th)) = (p["_move"].as_str(), pl.reply["thread"].as_str().filter(|_| !pl.events.is_empty())) { pl.events.push(crate::net::threadmove::made_ev(n, th, p["project"].as_str().unwrap_or(""))) } } // the hub's own (/give to a project)
            // Retire.archive: a running turn is interrupted first (the stop logged as Stop logs it), then AgentStop every time so an idle
            // process goes too; the agents module owns both (`agents.stop` when it registers one)
            if let Some(th) = pl.stop.clone() {
                let running = f.threads.get(&th).map_or(false, |t| t.turn == "running");
                if let Some(s) = self.agents() {
                    drop(f); // an agent may take long to stop: only this thread's own requests wait for it (`mine`)
                    // `_turn`: the driver moves the thread for the turn it stopped (settings/driver.rs `apply`), and not once a message has begun another
                    if let Some(turn) = p["_turn"].as_u64().filter(|_| who.client == 0) {
                        if running || !s.stop_turn(&th, turn).await { return vec![json!({"t":"reply","id":id,"ok":false,"error":crate::agents::OVERTAKEN})] }
                    } else {
                        if running { s.interrupt(&th).await }
                        s.stop(&th).await;
                    }
                    // Stop also retires pending cards on an otherwise idle thread.
                    // Re-read them before planning deletion to avoid a second close.
                    f = self.fold.lock().await;
                    if let Err(e) = f.sync(&hub.store) { return vec![json!({"t":"reply","id":id,"ok":false,"error":format!("{e:#}")})] }
                    ready(&mut f, hub);
                    if let Some(again) = plan(&f, now_s(), id, method, p, &cx) { pl = again }
                }
            }
            // Remove project: its agents stop first; other requests go on meanwhile
            if method == "project.remove" { if let Some(s) = self.agents() {
                let pid = p["project"].as_str().unwrap_or("");
                if f.projects.get(pid).is_some_and(|x| !x.removed) {
                    drop(f); s.project_stop(pid).await; f = self.fold.lock().await;
                    if let Err(e) = f.sync(&hub.store) { return vec![json!({"t":"reply","id":id,"ok":false,"error":format!("{e:#}")})] }
                }
            } }
            let mut clear = Vec::new();
            for event in &pl.events {
                let Some(owner) = event["id"].as_str() else { continue };
                let key = match event["$"].as_str() {
                    Some("ThreadDeleted") => {
                        let link = format!("git.link.{owner}");
                        if hub.setting(&link).await.is_some_and(|s| !s.is_empty()) {
                            clear.push(crate::files::history_guard::setting(&link, ""));
                        }
                        format!("git.confirm.{owner}")
                    },
                    Some("ProjectRemoved") => crate::files::history_guard::history(owner),
                    _ => continue,
                };
                if hub.setting(&key).await.is_some_and(|s| !s.is_empty()) {
                    clear.push(crate::files::history_guard::setting(&key, ""));
                }
            }
            pl.events.extend(clear);
            // a queued message leaves the queue in the commit in which its agent takes it: on a full disk, or when the hub ends in between, it would be in neither
            let (mut with, mut giving) = (vec![], None);
            if method == "queue.steer" && pl.act.is_some() {
                with = std::mem::take(&mut pl.events); let row = (p["thread"].as_str().unwrap_or("").to_string(), p["msg"].as_str().unwrap_or("").to_string());
                self.giving.lock().unwrap_or_else(|e| e.into_inner()).insert(row.clone()); giving = Some(Giving(self, row));
            }
            // a tighter mode: the running turn is told once it is saved, and the thread says what came of it (plan mode waits for the next turn)
            let mode = if method == "thread.modes" && p["runtime"].is_string() && pl.events[0]["interaction"] != "plan" { pl.events.iter().position(|e| e["kind"] == "mode").map(|i| pl.events.remove(i)) } else { None };
            // a looser one waits for the next turn, without a word, unless this turn was made tighter: the agent's side knows
            let looser = method == "thread.modes" && mode.is_none() && !pl.events.iter().any(|e| e["kind"] == "mode") && p["thread"].as_str().and_then(|t| f.threads.get(t)).is_some_and(|t| t.turn == "running" && plan::freedom(pl.events[0]["runtime"].as_str().unwrap_or("")) > plan::freedom(&t.runtime));
            let tc = std::time::Instant::now();
            if !pl.events.is_empty() && hub.commit_many(&pl.events).await.is_err() {
                if method == "project.remove" { drop(f); if let Some(s) = self.agents() { s.project_end(p["project"].as_str().unwrap_or("")).await } } // it is still there, and works again
                return vec![json!({"t":"reply","id":id,"ok":false,"error":"store write failed"})]
            }
            if tc.elapsed() > std::time::Duration::from_secs(2) { eprintln!("commands: {method}: its commit took {} ms", tc.elapsed().as_millis()); }
            // BotFx gone (thread.delete): the thread's browser page closes (the term lane's `browser.close`; no events)
            // the message `queue.steer` gives its agent, and the hold `queue.resume` cleared: that is set again when the agent does not take them
            let taken = (method == "queue.steer" && pl.act.is_some()).then(|| p["msg"].as_str().unwrap_or("").to_string());
            let unheld = method == "queue.resume" && !pl.events.is_empty();
            let wtc = pl.wt.clone().map(|(th, root, mode, src, op)| { let (pv, bd) = capture(&f, &th, &pl.events); (th, root, mode, src, pv, bd, op) });
            drop(_cancel_guard);
            drop(f); drop(mine); // what follows may wait on an agent or a helper: the next command must not wait with it
            if method == "project.move" { relocate::repair(hub,p,&pl.events,&mut pl.reply).await; }
            if let Some(note) = mode {
                let told = match self.agents() { Some(s) => s.tighten(p["thread"].as_str().unwrap_or(""), pl.events[0]["runtime"].as_str().unwrap_or("")).await, None => false };
                if !told { let _ = hub.commit(&note).await; }
            } else if looser { if let Some(s) = self.agents() { s.tighten(p["thread"].as_str().unwrap_or(""), pl.events[0]["runtime"].as_str().unwrap_or("")).await; } }
            // Settle: the log says settled first, then whatever the thread owns stops (a report that arrives meanwhile finds it settled)
            // Archive is Settle under its old name. Delete the same, but the threads it launched go on
            if let ("thread.settle" | "thread.archive" | "thread.delete", Some(s)) = (method, self.agents()) {
                let th = p["thread"].as_str().unwrap_or(""); if method == "thread.delete" { s.delete_work(th).await } else { s.settle_work(th).await }
            }
            if method == "project.remove" { if let Some(s) = self.agents() { s.project_end(p["project"].as_str().unwrap_or("")).await } }
            if method == "thread.delete" { if let Some(t) = crate::term::get(hub) { t.close_thread(p["thread"].as_str().unwrap_or("")).await } }
            // BotFx gone (thread.delete): the page closes after the reply, in a task (a slow helper must not hold anything)
            if method == "thread.delete" { if let Some(h) = hub.rpc_for("browser.close") { let (hub, th) = (hub.clone(), p["thread"].as_str().unwrap_or("").to_string()); tokio::spawn(async move { let _ = h.call(&hub, &Caller { gen: String::new(), client: 0 }, &json!(0), "browser.close", &json!({"thread": th})).await; }); } }
            // BotFx scratch (an out, so after the changes): the folder exists before the reply, and before anything runs in it
            if let Some(th) = pl.scratch.clone() { scratch_folder(hub, &th); }
            // Quick Chats: `<home>/chats/<thread>` exists synchronously before the reply (no git init)
            if let Some(th) = pl.chat.clone() { chat_folder(hub, &th); }
            if let Some((th, root, mode, src, pv, bd, op)) = wtc { worktree::spawn(hub.clone(), self.fold.clone(), th, root, mode, src, pv, bd, op) }
            // Home.start: the first message is a turn.start of the new thread (the agents module posts it, queued while the worktree is made); its failure is the reply's
            if let Some(("post", th, text)) = pl.act.clone() {
                let msg = th.strip_prefix("home-").unwrap_or("").to_string();
                let r = match hub.rpc_for("turn.start") { Some(h) => h.call(hub, who, &json!(0), "turn.start", &json!({"thread": th, "text": text, "msg": msg})).await.into_iter().next().unwrap_or(Value::Null), None => json!({"ok": false, "error": "no agent module is running"}) };
                if r["ok"] != true {
                    let mut x = json!({"t":"reply","id":id,"ok":false,"error":r["error"].as_str().unwrap_or("the message could not be delivered; send it again"),"thread":th});
                    if let Some(c) = r.get("errorCode") { x["errorCode"] = c.clone(); }
                    if let Some(m) = r.get("machine") { x["machine"] = m.clone(); }
                    return vec![x]
                }
            } else if let Some((kind, th, text)) = pl.act.clone() {
                let r = match self.agents() { Some(s) => match kind { "steer" => s.steer(&th, &text, with).await, "start_one" => s.start_one(&th, &text, with).await, _ => s.start_queued(&th, &text).await }, None => Err("no agent module is running".into()) };
                drop(giving);
                if let Err(why) = r { return vec![json!({"t":"reply","id":id,"ok":false,"error":self.not_taken(hub, &th, why, taken, unheld).await})] }
            }
            vec![pl.reply]
        })
    }
}

/// The conversation of a thread, newest first, for a handoff to another account (settings/driver.rs).
pub async fn entries(hub: &Arc<Hub>, th: &str) -> Option<Ctx> { Some(entries_of(hub, th).await) }
pub use plan::hand_text;
/// The newest of a thread's conversation, for a one-off answer about it: as much as a hand-over can carry and no more (a long thread is not read whole for a side question).
pub async fn recent(hub: &Arc<Hub>, th: &str) -> Ctx { entries_upto(hub, th, 256).await }
/// A thread's own entries, newest first: the rows filed under it that it wrote, not the messages it sent elsewhere.
pub(crate) async fn entries_of(hub: &Arc<Hub>, th: &str) -> Ctx { entries_upto(hub, th, usize::MAX).await }
fn hydrate_chunk_into(hub: &Arc<Hub>, th: &str, chunk: &[crate::model::Ent], out: &mut Vec<Line>) {
    match crate::model::hydrate_rows(&hub.store, chunk, false) {
        Ok(rows) => {
            for r in rows {
                if r.thread != th { continue }
                out.push(Line { id: r.id, msg: r.kind == "msg", role: r.role, kind: r.akind, text: r.text });
            }
        }
        Err(_) => {
            for &ent in chunk {
                if let Ok(r) = crate::model::Model::hydrate_row(&hub.store, ent, false) {
                    if r.thread != th { continue }
                    out.push(Line { id: r.id, msg: r.kind == "msg", role: r.role, kind: r.akind, text: r.text });
                }
            }
        }
    }
}
/// The newest `max` entries of a thread, newest first: the rows filed under it that it wrote, not the messages it sent elsewhere.
async fn entries_upto(hub: &Arc<Hub>, th: &str, max: usize) -> Ctx {
    if max == 0 || th.is_empty() { return Ctx::default() }
    let snap = { let m = hub.model().await; m.tail_ents_snap(th, max) };
    let ents = snap.resolve();
    let mut out = Vec::with_capacity(ents.len());
    for chunk in ents.chunks(256) {
        hydrate_chunk_into(hub, th, chunk, &mut out);
    }
    Ctx { entries: out, ..Default::default() }
}
/// Hydrate only the newest entries needed to exhaust `plan::HAND_BUDGET` (16k chars), plus the earliest
/// user message from the oldest end and exact omitted count when older entries remain.
/// Produces byte-for-byte identical `hand_text` output to `entries_of` while avoiding O(N) `store.get_many`
/// batches on huge threads.
pub(crate) async fn entries_for_handoff(hub: &Arc<Hub>, th: &str, max: usize) -> Ctx {
    if max == 0 || th.is_empty() { return Ctx::default() }
    let snap = { let m = hub.model().await; m.tail_ents_snap(th, max) };
    let ents = snap.resolve();
    if ents.is_empty() { return Ctx::default() }
    const HEAD_CHUNK: usize = 64;
    const TAIL_CHUNK: usize = 32;
    let mut out = Vec::with_capacity(ents.len().min(HEAD_CHUNK));
    let mut left = plan::HAND_BUDGET;
    let mut full = false;
    let mut consumed_ents = 0usize;
    let mut checked = 0usize;
    for chunk in ents.chunks(HEAD_CHUNK) {
        consumed_ents += chunk.len();
        hydrate_chunk_into(hub, th, chunk, &mut out);
        while checked < out.len() {
            let l = plan::hand_line(&out[checked]);
            let n = 1 + l.chars().count();
            if !full && n <= left { left -= n; } else { full = true; }
            checked += 1;
        }
        if full { break }
    }
    let rem = &ents[consumed_ents..];
    if rem.is_empty() {
        return Ctx { entries: out, ..Default::default() };
    }
    let mut first_user_line: Option<String> = None;
    let mut tail_buf = Vec::with_capacity(TAIL_CHUNK);
    'tail: for chunk in rem.rchunks(TAIL_CHUNK) {
        tail_buf.clear();
        hydrate_chunk_into(hub, th, chunk, &mut tail_buf);
        for l in tail_buf.iter().rev() {
            if l.msg && l.role == "user" {
                first_user_line = Some(plan::hand_line(l));
                break 'tail;
            }
        }
    }
    Ctx {
        entries: out,
        handoff: Some(plan::HandoffTail { extra_omitted: rem.len(), first_user_line }),
        ..Default::default()
    }
}

/// Start fresh (a halt card, agents/halt.rs): the recent conversation as a hand-over under `head`, and the person's newest message (newest
/// first entries; one Backplane wrote is not theirs), which runs again in the new session with the hand-over ahead of it.
pub(crate) async fn fresh_context(hub: &Arc<Hub>, th: &str, head: &str) -> (String, String) {
    let es = entries_upto(hub, th, 129).await.entries;
    let last = es.iter().find(|l| l.msg && l.role == "user" && !l.text.starts_with("[Backplane]") && !l.text.trim().is_empty()).map(|l| l.text.clone()).unwrap_or_default();
    let mut es = es; if es.first().map_or(false, |l| l.msg && l.role == "user" && l.text.trim() == last.trim()) { es.remove(0); }
    es.truncate(128);
    (if es.is_empty() { String::new() } else { plan::hand_text(head, &es, th) }, last)
}

/// The recent conversation of a thread whose agent session is gone, as the text that goes ahead of the message being run again (at most 128 items, the message itself left out):
/// "" when the thread has nothing yet. The same hand-over a fork or a provider switch makes (plan.rs `hand_text`).
pub(crate) async fn lost_session_context(hub: &Arc<Hub>, th: &str, sent: &str) -> String {
    let mut es = entries_upto(hub, th, 129).await.entries;
    if es.first().map_or(false, |l| l.msg && l.role != "assistant" && l.text.trim() == sent.trim()) { es.remove(0); } // the message about to run again is the newest entry
    es.truncate(128);
    if es.is_empty() { return String::new() }
    plan::hand_text(&format!("The agent session this thread was resuming is no longer available, so you start a new one. Recent conversation (at most 128 items), oldest first; use thread_read with threadId {th} for earlier history:"), &es, th)
}

/// What was said in a thread whose first turn a restart cut before its agent got anything, for the turn that carries it on; "" when nothing was.
pub(crate) async fn unread_context(hub: &Arc<Hub>, th: &str) -> String {
    let mut es = entries_upto(hub, th, 128).await.entries; es.retain(|l| l.msg);
    if es.is_empty() { return String::new() }
    plan::hand_text("The restart came before you were given anything. What was said to you, oldest first:", &es, th)
}

fn plain_folder(th: &str) -> bool {
    !th.is_empty() && !th.starts_with('.') && th.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// BotJob.scratch: `<home>/scratch/<thread>` made at once (a name that is not a plain folder name makes nothing), a git repository, and the thread's folder recorded.
fn scratch_folder(hub: &Arc<Hub>, th: &str) {
    if !plain_folder(th) { return }
    let path = hub.cfg.home.join("scratch").join(th);
    if std::fs::create_dir_all(&path).is_err() { return }
    let (hub, th, path) = (hub.clone(), th.to_string(), path.to_string_lossy().into_owned());
    tokio::spawn(async move {
        let _ = crate::files::git::proc_ro("git", &["init", "-q"], &path, &[]).await; // inside <home>/scratch: a home write
        let _ = hub.commit(&json!({"$":"WorktreeSet","id":th,"branch":"","worktree":path,"at":now_s()})).await;
    });
}

/// Quick Chats: `<home>/chats/<thread>` made synchronously before the reply (no git init).
fn chat_folder(hub: &Arc<Hub>, th: &str) {
    if !plain_folder(th) { return }
    let _ = std::fs::create_dir_all(hub.cfg.home.join("chats").join(th));
}

/// The provider and account binding a worktree job starts with (Hub.job.ready compares them when it reports): the thread's, as this step's events set them.
fn capture(f: &fold::Fold, th: &str, events: &[Value]) -> (String, String) {
    let provider = events.iter().find(|e| e["$"] == "ThreadCreated" && e["id"] == th).and_then(|e| e["provider"].as_str()).unwrap_or("").to_string();
    let key = format!("account.thread.{th}.{provider}");
    let binding = events.iter().find(|e| e["key"] == key.as_str()).and_then(|e| e["value"].as_str()).unwrap_or_else(|| f.setting(&key)).to_string();
    (provider, binding)
}

/// A base is a plain local branch name that exists in the project's repository (never origin's default, never "").
async fn check_base(root: &str, base: &str) -> Result<(), String> {
    let plain = !base.starts_with('-') && !base.contains("..") && !base.ends_with('/') && !base.ends_with(".lock") && base.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'));
    if !plain { return Err(format!("base \"{base}\" is not a local branch name")) }
    if root.is_empty() { return Err("Choose an existing project and retry this request.".into()) }
    let r = crate::files::git::run_ro(root, &["rev-parse", "--verify", "-q", &format!("refs/heads/{base}^{{commit}}")]).await;
    if r.code == 0 { Ok(()) } else { Err(format!("base branch \"{base}\" does not exist in this project")) }
}
