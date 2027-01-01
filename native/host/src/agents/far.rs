//! Threads on another of the owner's machines, for the tools: an agent's (or a bot's) `thread_*` call that names `<link>~<id>` or a `machine`
//! is asked of that machine as a signed `mcp.call` over /far/rpc (`Agents::far_route`), and the owning machine runs it for the caller
//! (`FarServe`, installed with `Hub::set_far_mcp`): the caller there is the thread `<link>~<its id>`, which is no thread of that machine's project
//! and may reach any of them. Everything is gated on the link being one of the owner's own machines (net/rpc.rs).
//! A thread launched from elsewhere reports back the same way a local one does: its turn ends and asks go to the launcher as `launch_report`.
use super::{lines::{hub_id, s as sv}, mcp::fail, now_s, Agents};
use crate::net::far;
use serde_json::{json, Value};
use std::sync::{Arc, Weak};

fn remote_task_title_key(tool: &str, args: &Value) -> (&'static str, Vec<(String, String)>) {
    match tool {
        "thread_launch" => {
            let proj = sv(args, "project").trim();
            if proj.is_empty() {
                ("task.title.thread.launch.generic", Vec::new())
            } else {
                ("task.title.thread.launch", vec![("project".to_string(), proj.to_string())])
            }
        }
        "thread_send" => ("task.title.thread.send", Vec::new()),
        "thread_interrupt" => ("task.title.thread.interrupt", Vec::new()),
        "thread_update" => ("task.title.thread.update", Vec::new()),
        "thread_settle" => ("task.title.thread.settle", Vec::new()),
        other => ("task.title.other", vec![("tool".to_string(), other.to_string())]),
    }
}

/// The tools that take a thread, and so may name one elsewhere
const ON_THREAD: &[&str] = &["thread_send", "thread_read", "thread_wait", "thread_interrupt", "thread_update", "thread_settle"];
/// The tools that need the file they name on this machine
const LOCAL_THINGS: &[&str] = &["kicad_code", "kicad_ipc", "kicad_edit", "kicad_sim", "kicad_ipc_status", "kicad_select", "kicad_bring_back", "kicad_export10", "altium_status", "altium_script", "altium_write", "viewer_show", "viewer_render", "mech_tab"];
/// SolidCraft's tools (agents/solidcad.rs) work on the project's files and the SolidCraft open on this machine: local like KiCad's.
fn local_thing(name: &str) -> bool { LOCAL_THINGS.contains(&name) || name.starts_with(super::solidcad::harness::PREFIX) }
/// The tools that take a `machine`
const ON_MACHINE: &[&str] = &["thread_list", "thread_launch"];

/// The owning side of a tool call from another machine.
pub struct FarServe(pub Weak<Agents>);
impl crate::api::FarMcp for FarServe {
    fn serve<'a>(&'a self, link: &'a str, from: &'a str, tool: &'a str, args: &'a Value) -> crate::api::Fut<'a, (bool, Value)> {
        Box::pin(async move {
            let Some(ag) = self.0.upgrade() else { return fail("agents are not running") };
            ag.far_serve(link, from, tool, args).await
        })
    }
}

/// `args` with the thread ids made local to `link` (the request as the owning machine takes it)
fn localized(link: &str, a: &Value) -> Value {
    let mut a = a.clone();
    if let Some(o) = a.as_object_mut() { for k in ["threadId", "parent"] { if let Some(s) = o.get(k).and_then(Value::as_str) { if far::is(s) && far::link(s) == link { o.insert(k.into(), Value::String(far::local(s))); } } } o.remove("machine"); }
    a
}
/// The owning machine's answer with its thread ids made `<link>~<id>` here
pub fn prefixed(link: &str, mut v: Value) -> Value {
    fn pre(link: &str, o: &mut Value, k: &str) { if let Some(s) = o.get(k).and_then(Value::as_str) { if !s.is_empty() && !far::is(s) { o[k] = Value::String(far::id(link, s)) } } }
    pre(link, &mut v, "threadId"); pre(link, &mut v, "parent");
    if let Some(s) = v.get_mut("status") { pre(link, s, "id"); pre(link, s, "parent") }
    if let Some(a) = v.get_mut("threads").and_then(Value::as_array_mut) { for t in a { pre(link, t, "id"); pre(link, t, "parent") } }
    v
}

impl Agents {
    /// The link a `machine` word names (a machine's name in any case, or its link id), among the owner's linked machines.
    pub fn machine_link(&self, word: &str) -> Option<String> {
        let w = word.trim().trim_start_matches('~').to_lowercase(); let ww = crate::bots::mesh::word(&w);
        self.hub.far_machines().into_iter().find(|(id, name, _)| id.to_lowercase() == w || name.to_lowercase() == w || (!ww.is_empty() && crate::bots::mesh::word(name) == ww)).map(|(id, _, _)| id)
    }

    /// A call that is about another machine: Some(answer) when it was sent there (or could not be), None when it is about this one.
    pub async fn far_route(self: &Arc<Self>, thread: &str, name: &str, a: &Value) -> Option<(bool, Value)> {
        // a launch named by project key, remote or name with no machine (Bub's "launch in Backplane"): the machine that has it (net/registry.rs
        // `resolve`: this one's copy, else the most recently active machine's); sent there as a launch with that machine, held if it is away
        let resolved; let a = if name == "thread_launch" && sv(a, "machine").trim().is_empty() && !sv(a, "project").trim().is_empty() && self.world().await.project_find(sv(a, "project")).is_none() {
            match crate::net::registry::resolve(&self.hub, sv(a, "project")) { Some((l, id)) if !l.is_empty() => { let mut b = a.clone(); b["machine"] = json!(l); b["project"] = json!(id); resolved = b; &resolved } _ => a }
        } else { a };
        let (link, tool) = if ON_THREAD.contains(&name) && far::is(sv(a, "threadId")) { (far::link(sv(a, "threadId")), name) }
            else if ON_MACHINE.contains(&name) && !sv(a, "machine").trim().is_empty() {
                match self.machine_link(sv(a, "machine")) { Some(l) => (l, name), None => return Some(fail(&format!("no machine of yours called {} is linked here (machine_list shows them)", sv(a, "machine")))) }
            } else { return None };
        if far::is(thread) { return Some(fail("a thread on another machine cannot ask a third")) }
        if let Err(denial) = crate::enterprise::policy::check_capability(&self.hub.cfg.home, crate::enterprise::policy::Capability::MachinesRemoteFar) {
            return Some(fail(&denial.message));
        }
        if tool == "thread_launch" && a.get("read_only").and_then(Value::as_bool) == Some(true) {
            return Some(fail("read_only is only supported for local thread_launch and delegate_task; remote machines do not guarantee pinned review mode"));
        }
        let args = localized(&link, a);
        if name == "thread_wait" { return Some(self.far_wait(&link, thread, &args).await) }
        // a message to a thread there: one id for every try, so a send whose answer was lost and goes again is taken once
        let args = if name == "thread_send" { let mut x = args; x["_msg"] = json!(hub_id("fs", now_s(), self.seq_n())); x } else { args };
        // a launch there: one id for every try too (`_launch`: the owner starts it once, however many times it is posted)
        let args = if name == "thread_launch" { let mut x = args; x["_launch"] = json!(hub_id("fl", now_s(), self.seq_n())); x } else { args };
        // Record every remote bot/agent execution in the hub's durable ActionStore so `bot_tasks_now`
        // surfaces live running/succeeded/failed/outcome_unknown rows with machine name & title.
        let action_id = args.get("_launch")
            .or_else(|| args.get("_msg"))
            .and_then(Value::as_str)
            .map(String::from)
            .unwrap_or_else(|| hub_id("fa", now_s(), self.seq_n()));
        let side_effecting = matches!(
            tool,
            "thread_launch" | "thread_send" | "thread_interrupt" | "thread_update" | "thread_settle"
        );
        let machine_name = self.hub.far_machines()
            .into_iter()
            .find(|(id, _, _)| id == &link)
            .map(|(_, n, _)| n)
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| link.clone());
        let (title_key, title_args) = remote_task_title_key(tool, &args);
        let action_key = crate::bots::action::ActionKey {
            realm: "personal".to_string(),
            bot_id: crate::bots::ident::BotId::new(thread),
            action_id: action_id.clone(),
        };
        let action_path = crate::present::bot_tasks::action_store_path(&self.hub.cfg.home);
        let start_ms = crate::hub::now_ms();
        let peer_known_away = self.hub.mirrors().away_since(&link).is_some();
        let mut recorded = false;
        if let Ok(mut store) = crate::bots::action::ActionStore::load_snapshot(&action_path) {
            let digest = crate::bots::action::digest_input(&serde_json::to_vec(&args).unwrap_or_default());
            // Read-only lookups (`thread_read`, `thread_list`) are kept out of visible task rows
            // (`visible = side_effecting`) so jobs are never buried by lookups.
            if store
                .reserve_keyed(
                    action_key.clone(),
                    1,
                    title_key,
                    title_args,
                    side_effecting,
                    side_effecting,
                    digest,
                    Some(crate::bots::action::ActionMachineRef {
                        mid: link.clone(),
                        name: machine_name.clone(),
                    }),
                    start_ms,
                )
                .is_ok()
            {
                if !peer_known_away {
                    let _ = store.mark_running(&action_key, 1, start_ms);
                }
                recorded = true;
            }
        }
        // started for a message of the person's: they are owed its end, from before it is asked for, so neither a restart here nor a machine that is away loses it
        let launch = if tool == "thread_launch" && args.get("report").and_then(Value::as_bool) != Some(false) { far::id(&link, args["_launch"].as_str().unwrap_or("")) } else { String::new() };
        let room = self.mailroom().filter(|_| !launch.is_empty());
        if let Some(m) = &room {
            let title = if sv(&args, "title").is_empty() { super::rules::title_of(sv(&args, "prompt")) } else { sv(&args, "title").to_string() };
            let ev = m.loop_open(thread, &launch, &title, true).await; if !ev.is_empty() { self.commit_events(ev).await }
        }
        let call_res = self.hub.far_call(&link, thread, tool, &args).await;
        if recorded {
            if let Ok(mut store) = crate::bots::action::ActionStore::load_snapshot(&action_path) {
                let end_ms = crate::hub::now_ms();
                match &call_res {
                    Ok((true, body)) => {
                        let res_ref = body
                            .get("threadId")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(|tid| far::id(&link, tid));
                        let _ = store.mark_succeeded(&action_key, res_ref, None, end_ms);
                    }
                    Ok((false, _)) => {
                        let _ = store.mark_failed(
                            &action_key,
                            crate::bots::action::ActionReason::PreExecutionDenied,
                            end_ms,
                        );
                    }
                    Err(e) => {
                        let held_for_away = matches!(name, "thread_send" | "thread_launch")
                            && e == "that machine is away"
                            && crate::net::farsend::global().is_some();
                        if !held_for_away {
                            if side_effecting && !peer_known_away {
                                let _ = store.mark_uncertain(
                                    &action_key,
                                    crate::bots::action::ActionReason::Timeout,
                                    end_ms,
                                );
                            } else {
                                let _ = store.mark_failed(
                                    &action_key,
                                    crate::bots::action::ActionReason::Timeout,
                                    end_ms,
                                );
                            }
                        }
                    }
                }
            }
        }
        Some(match call_res {
            Ok((ok, body)) => {
                let out = prefixed(&link, body);
                if let Some(m) = &room { let id = sv(&out, "threadId"); if ok && !id.is_empty() { m.loop_started(&launch, id, sv(&out, "title")).await } else { m.loop_drop(&launch).await } }
                if ok && name == "thread_launch" {
                    let remote_tid = sv(&out, "threadId").to_string();
                    if !remote_tid.is_empty() {
                        let remote_title = sv(&out, "title").to_string();
                        let raw_proj = sv(&out, "project");
                        let remote_proj_id = if !raw_proj.is_empty() {
                            if far::is(raw_proj) { raw_proj.to_string() } else { far::id(&link, raw_proj) }
                        } else {
                            let asked = sv(a, "project");
                            if asked.is_empty() || far::is(asked) { asked.to_string() } else { far::id(&link, asked) }
                        };
                        let remote_proj_name = {
                            let pn = sv(&out, "projectName");
                            if !pn.is_empty() {
                                pn.to_string()
                            } else {
                                let asked = sv(a, "project");
                                let pid = remote_proj_id.clone();
                                self.hub.mirrors().shown(|far| {
                                    far.iter()
                                        .find_map(|(_, st)| {
                                            st.projects.get(&pid)
                                                .or_else(|| st.projects.get(asked))
                                                .map(|p| p.title.clone())
                                        })
                                        .unwrap_or_default()
                                })
                            }
                        };
                        self.record_launched_link(
                            thread,
                            &remote_tid,
                            &remote_title,
                            &remote_proj_id,
                            &remote_proj_name,
                            &machine_name,
                            now_s(),
                        )
                        .await;
                    }
                }
                (ok, out)
            }
            // that machine cannot be reached now: the message waits here (net/farsend.rs) and goes, cutting into whatever runs there, the moment it is back
            Err(e) if name == "thread_send" && e == "that machine is away" && crate::net::farsend::global().is_some() => {
                let out = crate::net::farsend::global().unwrap(); let id = args["_msg"].as_str().unwrap_or("").to_string();
                if let Err(why) = out.hold_m(sv(a, "threadId"), &link, "mcp.call", &id, json!({"tool": "thread_send", "from": thread, "args": args}), crate::net::farsend::now_ms()) { return Some(fail(why)) }
                (true, json!({"threadId": sv(a, "threadId"), "state": "held", "note": format!("{e}: it waits here and is delivered, as an interrupt of whatever runs there, when that machine is back")}))
            }
            // a launch on a machine that is away (the desktop asleep): held the same way, started there when it is back; its reports come to the launcher as any launch's do
            Err(e) if name == "thread_launch" && e == "that machine is away" && crate::net::farsend::global().is_some() => {
                let out = crate::net::farsend::global().unwrap(); let id = args["_launch"].as_str().unwrap_or("").to_string();
                if let Err(why) = out.hold_m(thread, &link, "mcp.call", &id, json!({"tool": "thread_launch", "from": thread, "args": args}), crate::net::farsend::now_ms()) { if let Some(m) = &room { m.loop_drop(&launch).await } return Some(fail(why)) }
                (true, json!({"state": "queued", "machine": sv(a, "machine"), "note": format!("{e}: the launch waits here and starts there when that machine is back. Its reports come to you as messages then; end your turn rather than wait.")}))
            }
            Err(e) => { if let Some(m) = &room { m.loop_drop(&launch).await } fail(&e) }
        })
    }
    /// A tool that works on a local file (KiCad, the viewer) asked by a thread of no project (the uberbot, a bot) for a path this machine does not have:
    /// the error that says where it is done instead, a thread on the machine that has it. None: the tool runs here as before.
    pub async fn not_here(&self, thread: &str, name: &str, a: &Value) -> Option<String> {
        if !local_thing(name) { return None }
        let path = sv(a, "path").trim(); if path.is_empty() { return None }
        let no_project = self.world().await.threads.get(thread).map_or(false, |t| t.project.is_empty());
        if !no_project { return None }
        // (a path on a drive that does not answer: the tool itself says so)
        let p = path.to_string(); let up = std::path::Path::new(path).parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
        if crate::files::reach::apart(&up, move || async move { std::path::Path::new(&p).exists() }).await.unwrap_or(true) { return None }
        let here = crate::net::botnet::name().await;
        let elsewhere: Vec<String> = self.hub.far_machines().into_iter().map(|(_, n, _)| n).collect();
        Some(format!("{path} is not on this machine ({here}): {name} runs where the file is. Start a thread there with thread_launch {{machine, project}} (machine_list shows {}) and ask it to do this.",
            if elsewhere.is_empty() { "the machines".to_string() } else { elsewhere.join(", ") }))
    }
    /// thread_wait on a thread elsewhere: asked again every second until it is done or the time is up
    async fn far_wait(&self, link: &str, thread: &str, a: &Value) -> (bool, Value) {
        let end = tokio::time::Instant::now() + std::time::Duration::from_secs(super::tools::wait_clamp(a.get("timeoutMs").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(30000)));
        loop {
            match self.hub.far_call(link, thread, "thread_wait_now", a).await {
                Ok((true, mut body)) => {
                    let done = body["done"].as_bool().unwrap_or(false); let mail = !done && self.mail_waits(thread);
                    if mail { body["note"] = json!(super::arrive::WAIT_ENDED) }
                    if done || mail || tokio::time::Instant::now() >= end { return (true, prefixed(link, body)) }
                }
                Ok((false, body)) => return (false, body),
                Err(e) => return fail(&e),
            }
            tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
        }
    }

    /// machine_list: this machine and the linked ones, each with its projects (ids for thread_launch) and version/commit
    pub async fn tool_machines(self: &Arc<Self>, _thread: &str) -> (bool, Value) {
        let mut out = vec![json!({
            "name": "this machine",
            "here": true,
            "version": self.hub.cfg.version,
            "commit": self.hub.cfg.commit,
            "features": crate::net::peerver::PEER_FEATURES,
            "projects": self.local_projects().await,
        })];
        let peers = self.hub.far_machines();
        let results = futures_util::future::join_all(peers.into_iter().map(|(id, name, url)| async move {
            let r = self.hub.far_call(&id, "machine_list", "machine_list", &json!({})).await;
            (id, name, url, r)
        }))
        .await;
        for (id, name, url, r) in results {
            if let Ok((true, ref b)) = r {
                if crate::net::peerver::record_json(&self.hub.cfg.home, &id, b) {
                    crate::net::homemove::recheck_preflight_soon(&self.hub, &id);
                }
                if let Some(m) = b["models"].as_str().filter(|s| !s.is_empty()) {
                    self.hub.mirrors().set_models(&id, m);
                }
            }
            let mut row = machine_row(&id, &name, &url, r);
            if row.get("version").is_none() {
                crate::net::peerver::enrich_json(&self.hub.cfg.home, &self.hub.cfg.version, &id, &mut row);
            }
            out.push(row);
        }
        (true, json!({"machines":out}))
    }
    pub async fn local_projects(&self) -> Value {
        let here = self.hub.mirrors().here(); // (`key`: the project's one name across machines, present/merged.rs; thread_launch takes it)
        let projs: Vec<(String, String, String, String)> = {
            let w = self.world().await;
            w.projects.iter()
                .filter(|(_, p)| !p.1)
                .map(|(id, p)| (
                    id.clone(),
                    p.0.clone(),
                    w.roots.get(id).cloned().unwrap_or_default(),
                    w.st.get(&format!("project.link.{id}")).map(|s| s.into_owned()).unwrap_or_default(),
                ))
                .collect()
        };
        // (the keys the sidebar and the registry rows give them: origin and folder in the repository, a machine's clones apart; a linked
        // machine reads the folder back from the key, `Mirrors::set_origins_keyed`)
        let keys = crate::statehost::policies().and_then(|p| p.with_state(|st| crate::present::merged::local_keys_here(st, &here))).unwrap_or_default();
        let mut v: Vec<_> = projs.into_iter().map(|(id, name, folder, link)| {
            let origin = crate::mirror::origin_of_root(&folder);
            let key = keys.get(&id).cloned().unwrap_or_else(|| crate::present::merged::key_of(&crate::present::merged::ident(&origin, &crate::mirror::repo_rel_of_root(&folder)), &link, "", &here, &id));
            json!({"id":id,"name":name,"folder":folder,"origin":origin,"key":key})
        }).collect();
        v.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        Value::Array(v)
    }
    /// thread_list for a thread elsewhere: every project's threads, or the one `project` names
    async fn list_for_far(&self, a: &Value) -> (bool, Value) {
        let want = { let p = sv(a, "project").trim(); if p.is_empty() { None } else { let w = self.world().await; match w.project_find(p) { Some(id) => Some(id), None => return fail(&format!("no project {p} on this machine (machine_list shows them)")) } } };
        self.thread_page("", want.as_deref(), a).await
    }

    /// The owning side: `tool` for the thread `from` (named `<link>~<id>`) of another machine.
    pub async fn far_serve(self: &Arc<Self>, link: &str, from: &str, tool: &str, a: &Value) -> (bool, Value) {
        match tool {
            "thread_send" => self.tool_send(from, a).await,
            "thread_read" => self.tool_read(from, a).await,
            "thread_wait_now" => { let mut a = a.clone(); a["_now"] = json!(true); self.tool_wait(from, &a).await }
            "thread_interrupt" => self.tool_interrupt(from, a).await,
            "thread_update" => self.tool_update(from, a).await,
            "thread_settle" => self.tool_settle(from, a).await,
            "thread_launch" => self.tool_launch(from, a).await,
            "thread_list" => self.list_for_far(a).await,
            "machine_list" => (true, json!({
                "version": self.hub.cfg.version,
                "commit": self.hub.cfg.commit,
                "features": crate::net::peerver::PEER_FEATURES,
                "projects": self.local_projects().await,
                "models": crate::settings::models::info(),
            })),
            "launch_report" => self.far_report(link, from, a).await,
            // (from our own outbox, net/farsend.rs: a launch that waited for its machine started there)
            "launch_started" => { if let Some(m) = self.mailroom() { m.loop_started(&far::id(link, sv(a, "launch")), &far::id(link, sv(a, "thread")), sv(a, "title")).await } (true, json!({})) }
            "lock_acquire" | "lock_release" => {
                let mut args = a.clone();
                if !args["holder"].as_str().is_some_and(|h| h.starts_with("pid:")) {
                    args["holder"] = json!(format!("pid:remote-{link}-{}", from.replace('~', "-")));
                }
                let r = self.lock_http(&tool["lock_".len()..], &args).await;
                (r.get("error").is_none(), r)
            }
            // the document locks of a mirrored project, all in one: asked by this hub's own handler only (`MCP_REMOTE` does not name them)
            "locks_acquire" | "locks_release" => {
                let names: Vec<String> = a["names"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(String::from)).collect();
                let r = if tool == "locks_acquire" { self.locks_take(sv(a, "holder"), &names, sv(a, "note")).await } else { self.locks_let_go(sv(a, "holder"), &names).await };
                (r.get("error").is_none(), r)
            }
            _ => fail("not something this machine shares"),
        }
    }
    /// A report from a thread this thread launched on another machine: a message to it from `<link>~<thread>`
    async fn far_report(self: &Arc<Self>, _link: &str, from: &str, a: &Value) -> (bool, Value) {
        let to = sv(a, "to"); let text = sv(a, "text");
        if text.is_empty() || !self.world().await.threads.contains_key(to) { return fail("that thread is not here") }
        let msg = format!("t:{}:lr-{}", sv(a, "thread"), hub_id("r", now_s(), self.seq_n()));
        let thread = sv(a, "thread").to_string(); let _ = from;
        let unavailable = a["providerUnavailable"] == true;
        let dest = match self.mailroom() { Some(m) if unavailable => m.dest(&m.launcher(to).await).await, _ => to.to_string() };
        let tag = if unavailable { "provider_unavailable" } else { "" };
        match self.inbound("user", &dest, &msg, text, (thread, "launch".into(), tag.into()), vec![]).await { Ok(()) => (true, json!({"reported":true})), Err(e) => fail(&e) }
    }
    /// A report for a launcher on another machine (`to` is `<link>~<id>`): asked of that machine a few times, since the launcher may be away for a moment
    pub fn send_far_report(self: &Arc<Self>, thread: &str, to: &str, text: &str, unavailable: bool) {
        let (ag, thread, to, text) = (self.clone(), thread.to_string(), to.to_string(), text.to_string());
        tokio::spawn(async move {
            let link = far::link(&to); let args = json!({"to": far::local(&to), "text": text, "thread": far::id(&link, &thread), "providerUnavailable":unavailable});
            match ag.hub.far_call(&link, &thread, "launch_report", &args).await {
                Ok((true, _)) => {}
                Ok((false, b)) => eprintln!("agents: report to {to} refused: {b}"),
                // that machine is away: the report waits in the far outbox (net/farsend.rs) and goes when it is back, cutting into the launcher's turn there
                Err(e) if e != "that machine is away" => eprintln!("agents: report to {to} could not be sent: {e}"),
                Err(e) => match crate::net::farsend::global() {
                    Some(out) => if let Err(why) = out.hold_m(&to, &link, "mcp.call", &hub_id("fr", now_s(), ag.seq_n()), json!({"tool": "launch_report", "from": thread, "args": args}), crate::net::farsend::now_ms()) { eprintln!("agents: report to {to} could not be saved: {why}") },
                    None => eprintln!("agents: report to {to} could not be sent: {e}"),
                },
            }
        });
    }
}

/// One linked machine's row in machine_list, from what asking it for its projects gave: its projects; up but on an older
/// Backplane (`older`, with why, so it is not called away); or away.
pub fn machine_row(id: &str, name: &str, url: &str, r: Result<(bool, Value), String>) -> Value {
    match r {
        Ok((true, b)) => {
            let mut row = json!({"link":id,"name":name,"url":url,"away":false,"projects":b["projects"]});
            if let Some(v) = b["version"].as_str().filter(|s| !s.is_empty()) { row["version"] = json!(v); }
            if let Some(c) = b["commit"].as_str().filter(|s| !s.is_empty()) { row["commit"] = json!(c); }
            if b["features"].is_array() { row["features"] = b["features"].clone(); }
            row
        }
        Err(e) if e.starts_with(crate::net::rpc::OLDER) => json!({"link":id,"name":name,"url":url,"away":false,"older":true,"why":e,"projects":[]}),
        _ => json!({"link":id,"name":name,"url":url,"away":true,"projects":[]}),
    }
}
