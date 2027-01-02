//! data/1 additions for the phones (features "actions", "search", "models", "mentions", "bots", "notify"): each is a thin map onto the hub's own RPCs and
//! folds, so a phone does what the desktop does and the hub stays the one place that decides. Added requests (docs/PHONE-DATA.md):
//! `thread.act {thread, action: pin|unpin|settle|unsettle|archive|unarchive|delete|detach|reparent|rename, title?, parent?}` → `{thread}` (delete: `{}`) · `project.act {project, action: rename|color|icon|remove, title?, value?}` → `{}` ·
//! `search {q, archived?=false, limit?=30}` → `{threads, projects}` · `models.list` → `{models:{provider:[{value,label,ok,why}]}}` ·
//! `thread.model {thread, provider, model?, effort?}` → `{thread}` · `mentions.list {q?, kind?, limit?}` → `{items:[{sigil,id,label,detail}]}` (`@` bots, `>` threads, `%` projects, `#` rooms, `&` models) ·
//! `bots.list` → `{bots:[{id,name,thread,uber}], rooms:[{id,name,members}]}` · `bot.say {bot, text, clientId?}` → `{}` · `room.posts {room, limit?}` → `{posts}` · `room.post {room, text, clientId?}` → `{}`.
//! Viewers (feature "viewers", "files", "browser"; the hub's own kicad.watch, files, mech and bots.browser requests, run for the thread's folder):
//! `viewer.files {thread}` → `{root, pro, pcb, sch}` (the project's canonical KiCad files) · `viewer.watch {thread, kind: board|schematic|3d|3d-bare|3d-full|split|"" (stop), path?, tree?}` → `{root}`:
//! the plot frames then arrive on this socket as binary CBOR (`{t:"plot", key, fam, cs, box, edge, thick}`, a 3D model `{key, box3, n, mesh}`: kicad/plot.rs), `{t:"plot", key, none}` the same way ·
//! `viewer.layers {kind, present, off, focus, action?, value?}` → the menu and masks (present/viewer.rs `layer_reply`) · `viewer.refs {thread}` → `{refs:[{kind,label,commit}]}` · `viewer.compare {thread, kind, commit, bits?, path?}` → `{root}` ·
//! `viewer.probe {key,name,value}` → `{matches}`, `viewer.info {key,at,idx}` → `{info}` · `files.entries {thread, path?}` → `{dir, entries:[{dir,size,name}]}` ·
//! `mech.list {thread}` → the hub's listing · bytes of a file: GET /files/get?thread=&path=&token= · `browser {thread, op, ...}` → `{}` (bots.browser for the thread's page: takeover, handback, click {x,y 0..1000},
//! type, press, scroll, navigate, toolbar) · the page's newest frame: GET /bots/<thread>/screen.jpg, a new one announced by `{"t":"shot","bot":<thread>,"n":N}` (JSON, to every client that connected for viewers).
//! Diff and Review (features "diff", "review"): `viewer.diff {thread, from?, to?}` → `{diff, nogit?}` (the hub's git.diff: unified text) · `review.page {thread, page: bom|checks|release, a?, b?, commit?}` → `{report:{md, err, gate, line, tasks:[…]}}`
//! (review.bom / review.checks: Markdown the hub writes) · `review.tick {thread, index}` → `{ticked:{tasks}}` · `review.comment {thread, op: add|edit|resolve|reopen|drop, text?, id?, parent?, file?, layer?, x?, y?, item?}` → `{}` ·
//! `review.list {thread}` → `{comments:[{id, text, by, at, parent, resolved, file, layer, x, y, item, kind, side, l0, l1, held}]}` (the thread's review acts folded, oldest first).
//! The Diff page (feature "codereview"): `viewer.review {thread, scope?: thread|unstaged|staged, context?}` → `{review}`: the diff as rows the hub read, coloured and paired
//! (files/codeview.rs), each hunk's id and what may be done to it, what is staged, and the line comments on their rows · `viewer.hunk {thread, scope, context, action:
//! stage|unstage|discard|undo, file, hunk, lines?}` → `{text, review}` · `review.code {thread, op: add|edit|resolve|reopen|drop|send, file?, side?, l0?, l1?, text?, send?, id?,
//! ids?, parent?, note?, scope?, context?}` → `{id, sent?}`: a line comment kept for the review being written, or sent to the thread's agent at once (`send`), and the review sent (`op: send`).
//! Picker (feature "picker"): `thread.picker {thread?, provider?, model?, effort?, runtime?}` → `{picker:{chip, sections:[{title, action, choices:[{label, value, on, ok, why}]}]}}` (a thread's own, or a new thread's from what is given) ·
//! `thread.pick {thread, action: model|effort|provider|runtime|account, value}` → `{thread}`: the desktop's picker, the same requests it sends (a thread's picker also lists
//! its Account, `value` "<profile>\u{1f}<epoch>" or "" for the CLI's own login, and its Usage, rows to read).
//! Pushes on a `lists` subscription: `{"k":"notify","kind":"needs_you"|"done"|"reminder"|"digest","thread","ask","key","title","body","badge","through"}` when the uberbot's gate lets one
//! through (never for a turn's end or an ask by themselves: native/host/src/push), and `{"k":"clear","keys","badge"}` when one is dealt with.
use super::*;

/// The approval levels a request may name.
const RUNTIMES: &[&str] = &["approval-required", "auto-accept-edits", "auto", "full-access"];
const THREAD_ACTS: &[&str] = &["pin", "unpin", "settle", "unsettle", "archive", "unarchive", "delete", "detach", "back"];

/// The composer's chip as the desktop draws it: "claude / opus / high".
pub fn chip(provider: &str, model: &str, effort: &str) -> String { format!("{provider} / {} / {}", if model.is_empty() { "default" } else { model }, if effort.is_empty() { "auto" } else { effort }) }

/// `picker_sections` for the models info given (a thread's own account's catalog laid over the hub's, present/keys.rs `info_for_thread`).
/// `speed` is the thread's `speed.<thread>`: a model with a speed past Normal gets a Speed section, the dial's detents (agents/speed.rs), after Effort.
pub fn picker_sections_of(info: &Value, models: &Value, provider: &str, model: &str, effort: &str, speed: &str, runtime: &str) -> Value {
    let k = crate::present::keys::picker_with(provider, model, effort, "", info.is_object().then_some(&info));
    let plain = |list: &Value, strip: bool| -> Vec<Value> { list.as_array().into_iter().flatten().map(|c| { let v = c["value"].as_str().unwrap_or(""); let ok = c["ok"].as_bool().unwrap_or(true);
        let note = c["note"].as_str().unwrap_or("");
        let mut o = json!({"label":c["label"],"value":if strip { v.trim_start_matches('@') } else { v },"on":c["on"],"ok":ok,"why":if ok { "" } else { note }});
        if ok && !note.is_empty() { o["note"] = json!(note); }
        o }).collect() };
    let default_note = info["about"][provider]["labels"]["default"].as_str().unwrap_or("");
    let mut default_row = json!({"label":"default","value":"","on":model.is_empty(),"ok":true,"why":""});
    if !default_note.is_empty() { default_row["note"] = json!(default_note); }
    let mut rows = vec![default_row];
    for r in models[provider].as_array().into_iter().flatten() { let v = r["value"].as_str().unwrap_or(""); if !v.is_empty() { rows.push(json!({"label":r["label"],"value":v,"on":v == model,"ok":r["ok"],"why":r["why"]})) } }
    if !model.is_empty() && !rows.iter().any(|c| c["value"] == model) { rows.push(json!({"label":model,"value":model,"on":true,"ok":true,"why":""})) }
    let efforts = plain(&k["efforts"], false);
    let mut sections = vec![json!({"title":"Model","action":"model","choices":rows})];
    if !efforts.is_empty() { sections.push(json!({"title":"Effort","action":"effort","choices":efforts})) }
    let speeds = crate::agents::speed::detents(info, provider, model, speed);
    if !speeds.is_empty() { sections.push(json!({"title":"Speed","action":"speed","dial":true,"choices":speeds.iter().map(|d| json!({"label":d["label"],"value":d["value"],"on":d["on"],"ok":true,"why":"","cost":d["cost"]})).collect::<Vec<_>>()})) }
    sections.push(json!({"title":"Provider","action":"provider","choices":plain(&k["providers"], true)}));
    sections.push(json!({"title":"Permissions","action":"runtime","choices":plain(&crate::present::keys::permissions(runtime)["choices"], false)}));
    let now = crate::agents::speed::effective(info, provider, model, speed);
    json!({"chip":format!("{}{}", chip(provider, model, effort), if now.is_empty() { String::new() } else { format!(" / {}", crate::agents::speed::label(now)) }),"sections":sections})
}

/// The link id if a data/1 request targets a linked machine (via a far `thread`, `project`, or `on` param).
fn far_link_of(p: &Value) -> String {
    let th = s(p, "thread");
    if machines::is_far(th) { return crate::net::far::link(th) }
    let on = s(p, "on");
    if !on.is_empty() && !machines::is_far(on) { return on.to_string() }
    let pr = s(p, "project");
    if machines::is_far(pr) { return crate::net::far::link(pr) }
    String::new()
}

/// Models info JSON for a local or far target: the owner's synced models for a far link (or `Value::Null`
/// when unknown / older peer so agents stay selectable instead of falsely "not installed"), else this hub's.
pub(super) fn models_info_for(hub: &Hub, far_link: &str) -> Value {
    if !far_link.is_empty() {
        return hub
            .mirrors()
            .models(far_link)
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .filter(|v| v.is_object())
            .unwrap_or(Value::Null);
    }
    serde_json::from_str(&crate::settings::models::info()).unwrap_or(Value::Null)
}

async fn picker(hub: &Arc<Hub>, p: &Value) -> Result<Value, Value> {
    let th = s(p, "thread");
    let now = if th.is_empty() { Value::Null } else { thread_now(hub, th).await? };
    let far_link = far_link_of(p);
    let is_far = !far_link.is_empty();
    // a new thread: what the phone has chosen so far, else what `thread.create` gives one that names nothing: the hub's default agent and model, and `new_thread_runtime`
    let setting = |k: &str| crate::statehost::policies().and_then(|x| x.with_state(|st| st.settings.get(k).cloned())).flatten().unwrap_or_default();
    let pick = |k: &str, dflt: String| if p.get(k).is_some() { s(p, k).to_string() } else if th.is_empty() { dflt } else { s(&now, k).to_string() };
    let info = models_info_for(hub, &far_link);
    let provider = pick("provider", {
        let d = if is_far {
            crate::settings::models::default_agent(&setting("agent.provider"), &info, &[])
        } else {
            crate::settings::models::default_now(&setting("agent.provider"), &setting("accounts.inventory"))
        };
        if d.is_empty() { "claude".into() } else { d }
    });
    let raw_model = pick("model", if p.get("provider").is_some() { String::new() } else { setting("agent.model") });
    // a local thread's own account's catalog (the one the desktop's picker lists) over the hub's detected list
    let info = if !is_far && !th.is_empty() && p.get("provider").is_none() { crate::statehost::policies().and_then(|x| x.with_state(|st| crate::present::keys::info_for_thread(st, th, &info))).unwrap_or(info) } else { info };
    let model = crate::settings::models::sanitize_model(&provider, &raw_model, info.is_object().then_some(&info));
    let models = crate::settings::models::all_value_of(&info);
    let mut out = picker_sections_of(&info, &models, &provider, &model, &pick("effort", String::new()), &pick("speed", String::new()), &pick("runtime", new_thread_runtime(hub).into()));
    let ent_pol = crate::enterprise::policy::state_for(&hub.cfg.home);
    if ent_pol.is_enforced() {
        if let Some(sections) = out["sections"].as_array_mut() {
            for sec in sections {
                let action = sec["action"].as_str().unwrap_or("").to_string();
                if let Some(choices) = sec["choices"].as_array_mut() {
                    for ch in choices {
                        if !ch["ok"].as_bool().unwrap_or(true) { continue }
                        let val = ch["value"].as_str().unwrap_or("").to_string();
                        let check = match action.as_str() {
                            "provider" => ent_pol.check_llm(&val, "", None, ""),
                            "model" => ent_pol.check_llm(&provider, &val, None, ""),
                            "effort" => ent_pol.check_effort(&val),
                            _ => Ok(()),
                        };
                        if let Err(denial) = check {
                            ch["ok"] = json!(false);
                            ch["why"] = json!(denial.message);
                        }
                    }
                }
            }
        }
    }
    let raw_favs = hub.setting(crate::settings::models::FAVORITES_KEY).await.unwrap_or_default();
    out["favorites"] = json!(crate::settings::models::favorite_rows(&info, &raw_favs, &provider, &model));
    out["favoriteKeys"] = json!(crate::settings::models::parse_favorite_keys(&raw_favs));
    out["agents"] = crate::present::keys::picker_agents(info.is_object().then_some(&info));
    // what the organization does not allow is listed and off for every agent, as in the sections: a phone browses them all before it sets one
    if ent_pol.is_enforced() {
        for (agent, a) in out["agents"].as_object_mut().into_iter().flatten() {
            for m in a["models"].as_array_mut().into_iter().flatten() {
                let denied = ent_pol.check_llm(agent, m["value"].as_str().unwrap_or(""), None, "").err();
                if let Some(d) = denied { m["ok"] = json!(false); m["why"] = json!(d.message) }
            }
        }
    }
    // a local thread's: its account and what that has left, the one chip's words as the desktop draws it (a new thread has no account yet)
    if !is_far && !th.is_empty() && p.get("provider").is_none() {
        let (extra, combo) = crate::statehost::policies().and_then(|x| x.with_state(|st| { let n = crate::hub::now_ms() / 1000; (crate::present::keys::account_sections(st, th, n), crate::present::keys::combo_of(st, th, n)) })).unwrap_or_default();
        if let Some(a) = out["sections"].as_array_mut() { let at = a.iter().position(|x| x["action"] == "provider").unwrap_or(a.len()); for (i, x) in extra.into_iter().enumerate() { a.insert(at + i, x) } }
        if let Some(c) = combo["full"].as_str().filter(|c| !c.is_empty()) { out["chip"] = json!(c) }
    }
    Ok(json!({"picker":out}))
}

/// A thread's background work and locks, the rows the desktop's panel shows.
/// With what the thread's subagent log says (present/panels.rs `subs_at`): each subagent row's harness, model, steps, how long, and its drill-down.
pub async fn work_now(hub: &Hub, thread: &str) -> Value {
    let log = hub.sub_log_for(thread).await; let now = crate::agents::now_s();
    crate::statehost::policies().and_then(|p| p.with_state(|st| crate::present::panels::subs_at(st, thread, &log, now))).unwrap_or(Value::Null)
}
/// The thread's queue as the desktop's strip has it: `{rows, more}` (session/composer.rs `queue_json`).
pub fn queue_now(thread: &str) -> Value {
    crate::statehost::policies().and_then(|p| p.with_state(|st| {
        let running = st.threads.get(thread).map_or(false, |t| t.turn == crate::state::Turn::Running);
        let (rows, more) = crate::session::composer::queue_json(st.queue.get(thread).map(Vec::as_slice).unwrap_or(&[]), running);
        json!({"rows":rows,"more":more})
    })).map(|mut q| { with_unsent(&mut q, thread); q }).unwrap_or_else(|| { let mut q = json!({"rows":[],"more":""}); with_unsent(&mut q, thread); q })
}
/// Authoritative text of a queued message from policy state (so `q-edit` never returns stale caller text).
fn queued_text(hub: &Hub, thread: &str, msg: &str) -> Option<String> {
    crate::statehost::policy_of(hub)
        .and_then(|p| p.with_state(|st| st.queue.get(thread).and_then(|q| q.iter().find(|(m, _)| m == msg).map(|(_, t)| t.clone()))).flatten())
        .or_else(|| crate::statehost::policies().and_then(|p| p.with_state(|st| st.queue.get(thread).and_then(|q| q.iter().find(|(m, _)| m == msg).map(|(_, t)| t.clone()))).flatten()))
}
/// A thread elsewhere's messages that have not reached its machine go first (net/farsend.rs rows: Sending, Unsent, Refused; Edit and Remove are o-edit, o-remove).
fn with_unsent(q: &mut Value, thread: &str) {
    if let Some(rows) = q["rows"].as_array_mut() { for (i, r) in crate::session::composer::unsent_rows(thread).into_iter().enumerate() { rows.insert(i, r) } }
}
/// Who holds what: every lock with a holder or a queue.
pub async fn locks_now(_hub: &Hub) -> Value {
    let now = crate::agents::now_s();
    json!(crate::statehost::policies()
        .and_then(|p| p.with_state(|st| crate::present::panels::locks(st, now, |t| st.threads.get(t).map_or_else(|| t.to_string(), |x| x.title.clone()))))
        .unwrap_or_default())
}
async fn thread_now(hub: &Arc<Hub>, id: &str) -> Result<Value, Value> {
    if machines::is_far(id) {
        let snap = { let g = hub.model().await; ThreadSnap::capture(hub.store.path(), &g, id) };
        return thread_row_from_snap(hub, snap.as_ref(), id, &HashMap::new(), &HashMap::new()).ok_or_else(|| err("unknown thread"))
    }
    // the planner's events are committed before its reply; read the model again for the thread as it is now
    let snap = { let g = hub.model().await; ThreadSnap::capture(hub.store.path(), &g, id) }.ok_or_else(|| err("unknown thread"))?;
    let asks = open_ask_counts(hub);
    Ok(thread_json_from_snap(hub, id, &snap, &asks))
}
fn known_thread(m: &crate::model::Model, id: &str) -> bool { m.threads.get(id).map_or(false, |t| !t.deleted) }
/// A thread's provider: this hub's from its model, a linked machine's from that machine's mirror ("" for one neither has).
fn provider_now(hub: &Hub, m: &crate::model::Model, id: &str) -> String {
    if let Some(t) = m.threads.get(id) { return t.provider.clone() }
    if !machines::is_far(id) { return String::new() }
    hub.mirrors().shown(|fars| machines::holder(fars, id).and_then(|(_, st)| st.threads.get(id)).map(|t| t.provider.clone())).unwrap_or_default()
}
/// `thread.pick`'s request for the desktop picker's choices: the method and params, the thread named as given (`<link>~<id>` kept, for the far router).
fn pick_request(action: &str, th: &str, value: &str) -> (&'static str, Value) {
    match action {
        "effort" => ("thread.effort", json!({"thread":th,"effort":value})),
        "speed" => ("thread.speed", json!({"thread":th,"speed":value})),
        "provider" => ("thread.provider", json!({"thread":th,"provider":value})),
        "runtime" => ("thread.modes", json!({"thread":th,"runtime":value})),
        "interaction" => ("thread.modes", json!({"thread":th,"interaction":value})),
        _ => ("thread.modes", json!({"thread":th,"model":value})),
    }
}
/// `thread.model`'s one request: the same agent takes it all as `thread.modes`, another one as `thread.provider`. Effort, speed and approvals go along when they
/// are named, "" (the model's own) too; what is not named stays as it is.
fn set_request(p: &Value, same: bool) -> (&'static str, Value) {
    let mut q = json!({"thread":p["thread"],"model":s(p, "model")});
    if !same { q["provider"] = p["provider"].clone() }
    for k in ["effort", "speed"] { if p[k].is_string() { q[k] = p[k].clone() } }
    if !s(p, "runtime").is_empty() { q["runtime"] = p["runtime"].clone() }
    (if same { "thread.modes" } else { "thread.provider" }, q)
}
fn set_again(p: &Value, same: bool) -> Vec<(&'static str, Value)> {
    ["effort", "speed", "runtime"].into_iter().filter(|k| p[*k].is_string() && !(*k == "runtime" && (same || s(p, k).is_empty())))
        .map(|k| pick_request(k, s(p, "thread"), s(p, k))).collect()
}
/// A thread of this hub, or one of a linked machine this hub mirrors.
pub(super) fn known_any(hub: &Hub, m: &crate::model::Model, id: &str) -> bool { known_thread(m, id) || (machines::is_far(id) && hub.far().map_or(false, |f| f.has(id))) }

fn contains(hay: &str, needle: &str) -> bool { hay.to_lowercase().contains(needle) }

/// Whether an account method is of a Google account: only the two that name one. The page and the charts are nobody's, whatever else came with the request.
fn googles(m: &str, p: &Value) -> bool { matches!(m, "account.view" | "account.act") && crate::google::phone::is(s(p, "profile")) || m == "account.act" && s(p, "provider") == "google" && s(p, "action") == "add" }

/// Accounts on a phone (feature "accounts"; settings/accounts_phone.rs draws them): the hub's own `accounts` request, as this connection. A data/1 socket is admitted only with the
/// hub's token or a paired device's (every pairing is full access; a linked machine never holds one), so it is granted the accounts the way a desktop view is by naming
/// `accountProfiles`, and the grant ends with the connection. `account.act {profile?, provider?, action: signin|add|code|cancel|check|remove, label?, code?}` answers the account
/// as `account.view {profile}` does (`{account}`), or the page after a remove.
async fn accounts(hub: &Arc<Hub>, c: &mut Conn, m: &str, p: &Value) -> Result<Value, Value> {
    use crate::settings::accounts_phone as ph;
    crate::settings::accounts_hub::grant_client(&c.gen, c.client);
    let (zone, now) = (hub.setting("tz.machine").await.unwrap_or_default(), crate::hub::now_ms() / 1000);
    let list = |r: Value| r["result"].clone();
    // the charts are read, whatever else is asked with them: `profile`, `provider` and `action` belong to the account methods below
    if m == "accounts.usage" { return Ok(list(rpc(hub, c, "accounts", json!({"op":"usage","frame":p["frame"]})).await?)) }
    let id = s(p, "profile").to_string();
    let one = |snap: &Value, id: &str| ph::view(snap, id, &zone, now).map(|a| json!({"account":a})).ok_or_else(|| err("that account is gone"));
    // Google (google/phone.rs): a third provider, `google:<id>` profiles
    let g = crate::google::get();
    if let Some(g) = &g { if googles(m, p) {
        return match m {
            "account.view" => g.phone_view(&id).await.map(|a| json!({"account":a})).ok_or_else(|| err("that account is gone")),
            "account.act" => match g.phone_act(p).await {
                Ok(Some(a)) => Ok(json!({"account":a})),
                Ok(None) => { let r = rpc(hub, c, "accounts", json!({"op":"list"})).await?; let mut page = ph::page(&list(r), &zone, now); if let Some(a) = page["providers"].as_array_mut() { a.push(g.phone_provider().await) } Ok(page) }
                Err(e) => Err(err(&e)),
            },
            _ => Err(err("no such account method")),
        }
    } }
    match m {
        "accounts.page" => { let r = rpc(hub, c, "accounts", json!({"op":"list"})).await?; let mut page = ph::page(&list(r), &zone, now); if let Some(g) = &g { if let Some(a) = page["providers"].as_array_mut() { a.push(g.phone_provider().await) } } Ok(page) }
        "account.view" => { let r = rpc(hub, c, "accounts", json!({"op":"list"})).await?; one(&list(r), &id) }
        _ => {
            let action = s(p, "action");
            let attempt = |snap: &Value| snap["attempts"].as_array().and_then(|a| a.iter().filter(|x| x["profile"] == id.as_str()).last()).and_then(|x| x["id"].as_str()).unwrap_or("").to_string();
            let snap = match action {
                "add" => {
                    let group = s(p, "provider"); if !ph::GROUPS.contains(&group) { return Err(err("provider: claude, claude-sync or codex")) }
                    // claude-sync: a Claude sync token (its sign-in is `claude setup-token`, settings/accounts_sync.rs)
                    let (provider, sync) = if group == "claude-sync" { ("claude", true) } else { (group, false) };
                    let before = list(rpc(hub, c, "accounts", json!({"op":"list"})).await?);
                    let label = if sync { ph::new_sync_label(&before, s(p, "label")) } else { ph::new_label(&before, provider, s(p, "label")) };
                    let r = list(rpc(hub, c, "accounts", json!({"op":"add","provider":provider,"label":label,"kind":if sync { "sync" } else { "" }})).await?);
                    let made = r["profiles"].as_array().and_then(|a| a.iter().filter(|x| x["provider"] == provider && x["label"] == label.as_str()).last()).and_then(|x| x["id"].as_str()).unwrap_or("").to_string();
                    if made.is_empty() { return Err(err("the account could not be added")) }
                    let r = list(rpc(hub, c, "accounts", json!({"op":"login","profile":made,"mode":"device"})).await?);
                    return one(&r, &made);
                }
                "signin" => list(rpc(hub, c, "accounts", json!({"op":"login","profile":id,"mode":"device"})).await?),
                "check" => list(rpc(hub, c, "accounts", json!({"op":"status","profile":id,"asked":true})).await?),
                // the saved default names this account's number before its last sign-in: the person says it is still the one (`accounts.default`, as the desktop's button)
                "default" => {
                    let cur = list(rpc(hub, c, "accounts", json!({"op":"list"})).await?);
                    let Some(a) = cur["profiles"].as_array().and_then(|a| a.iter().find(|x| x["id"] == id.as_str())) else { return Err(err("that account is gone")) };
                    rpc(hub, c, "accounts.default", json!({"provider":a["provider"],"profile":id,"epoch":a["epoch"]})).await?;
                    list(rpc(hub, c, "accounts", json!({"op":"list"})).await?)
                }
                "code" | "cancel" => {
                    let cur = list(rpc(hub, c, "accounts", json!({"op":"list"})).await?); let att = attempt(&cur);
                    let q = if action == "code" { json!({"op":"respond","profile":id,"attempt":att,"code":s(p, "code")}) } else { json!({"op":"cancel","profile":id,"attempt":att}) };
                    list(rpc(hub, c, "accounts", q).await?)
                }
                "remove" => { let r = list(rpc(hub, c, "accounts", json!({"op":"remove","profile":id})).await?); return Ok(ph::page(&r, &zone, now)) }
                _ => return Err(err("action: signin, add, code, cancel, check, default or remove")),
            };
            one(&snap, &id)
        }
    }
}

/// An accounts answer as a paired browser gets it: only the buttons it may press (webpolicy.rs: a sign-in's steps; never Remove, a bot's grant or a
/// new sync token), so the page offers nothing the hub would refuse. `web: true` says so to the page.
pub fn for_browser(mut v: Value) -> Value {
    use super::webpolicy::{policy, Policy};
    let may = |p: Value| policy("account.act", &p) != Policy::Denied;
    if let Some(a) = v.get_mut("account") {
        if let Some(acts) = a.get_mut("actions").and_then(Value::as_array_mut) { acts.retain(|x| may(json!({"action": s(x, "action")}))) }
        if a["message"] == crate::settings::accounts_people::OUTDATED { a["message"] = json!("") } // the page shows no default, and has no button for it
        a["remove"] = json!(""); a["web"] = json!(true);
    }
    if let Some(ps) = v.get_mut("providers").and_then(Value::as_array_mut) {
        for pv in ps { if !may(json!({"action":"add","provider":s(pv, "provider")})) { pv["add"] = json!("") } }
        v["web"] = json!(true);
    }
    v
}

/// Fast-path dispatch for diff/review and account requests (`viewer.diff`, `viewer.review`,
/// `viewer.hunk`, `viewer.git`, `review.*`, `accounts.*`, `account.*`) so they never enter the
/// large `data::call_core` or `ext::call` debug stack frames, keeping worker stack usage well
/// under 1 MiB on Windows/macOS/Linux debug builds.
pub async fn call_fast(hub: &Arc<Hub>, c: &mut Conn, m: &str, p: &Value, is_browser: bool) -> Option<Result<Value, Value>> {
    if matches!(m, "viewer.diff" | "viewer.review" | "viewer.hunk" | "viewer.git" | "review.page" | "review.tick" | "review.comment" | "review.code" | "review.list") {
        return review_boxed(hub, c, m, p).await;
    }
    if matches!(m, "accounts.page" | "accounts.usage" | "account.view" | "account.act") {
        return Some(accounts_boxed(hub, c, m, p, is_browser).await);
    }
    None
}

#[inline(never)]
fn accounts_boxed<'a>(hub: &'a Arc<Hub>, c: &'a mut Conn, m: &'a str, p: &'a Value, is_browser: bool) -> crate::api::Fut<'a, Result<Value, Value>> {
    Box::pin(async move {
        let v = accounts(hub, c, m, p).await?;
        Ok(if is_browser { for_browser(v) } else { v })
    })
}

#[inline(never)]
fn review_boxed<'a>(hub: &'a Arc<Hub>, c: &'a mut Conn, m: &'a str, p: &'a Value) -> crate::api::Fut<'a, Option<Result<Value, Value>>> {
    Box::pin(review(hub, c, m, p))
}

#[inline(never)]
pub fn call_boxed<'a>(hub: &'a Arc<Hub>, c: &'a mut Conn, m: &'a str, p: &'a Value, is_browser: bool) -> crate::api::Fut<'a, Option<Result<Value, Value>>> {
    Box::pin(call(hub, c, m, p, is_browser))
}

// Desktop web uses data/1 instead of GPUI's view.open handshake. Continue
// records the suggested star even if the person never picked another account.
fn onboarding_account_pick(m: &str, p: &Value, is_browser: bool) -> bool {
    !is_browser && m == "onboard.act" && p["web"] == true
        && matches!(s(p, "action"), "ob-star" | "ob-next")
}

pub async fn call(hub: &Arc<Hub>, c: &mut Conn, m: &str, p: &Value, is_browser: bool) -> Option<Result<Value, Value>> {
    Some(match m {
        "thread.act" => Box::pin(thread_act(hub, c, p)).await,
        "thread.move_project" => {
            let (th, proj) = (s(p, "thread"), s(p, "project"));
            if th.is_empty() || proj.is_empty() { Err(err("thread and project")) } else {
                match rpc(hub, c, "thread.move_project", json!({"thread":th,"project":proj})).await {
                    Ok(_) => thread_now(hub, th).await.map(|t| json!({"thread":t})),
                    Err(e) => Err(e),
                }
            }
        }
        "thread.move_machine" => {
            let th = {
                let x = s(p, "source");
                if x.is_empty() { s(p, "thread") } else { x }
            };
            let to = s(p, "to");
            if th.is_empty() || to.is_empty() { Err(err("thread and to")) } else {
                let mut q = p.clone();
                if crate::net::far::is(th) {
                    if let Some(o) = q.as_object_mut() {
                        o.remove("thread");
                        o.insert("source".into(), json!(th));
                    }
                }
                rpc(hub, c, "thread.move_machine", q).await.map(|r| r["result"].clone())
            }
        }
        "chats.list" => Box::pin(chats(hub, p)).await,
        "device.register" | "device.drop" | "device.prefs" | "push.seen" | "push.clear" | "desk.look" => rpc(hub, c, m, p.clone()).await.map(|_| json!({})),
        "push.state" | "push.status" | "push.test" | "push.mark_all_read" => rpc(hub, c, m, p.clone()).await.map(|r| r["result"].clone()),
        "push.prefs" => {
            for k in [crate::push::QUIET, crate::push::QUIET_URGENT, crate::push::DESK_TIMEOUT] { if let Some(v) = p[k].as_str() { if let Err(e) = rpc(hub, c, "setting.set", json!({"key":k,"value":v})).await { return Some(Err(e)) } } }
            Ok(json!({}))
        }
        "project.act" => {
            let (id, act) = (s(p, "project"), s(p, "action"));
            if !hub.model().await.projects.get(id).map_or(false, |x| !x.removed) { return Some(Err(err("unknown project"))) }
            match act {
                "rename" => rpc(hub, c, "project.rename", json!({"project":id,"title":s(p, "title")})).await.map(|_| json!({})),
                "remove" => rpc(hub, c, "project.remove", json!({"project":id})).await.map(|_| json!({})),
                // the badge: `color` takes a tint name, `icon` an icon name (present/badge.rs lists both; "" takes the default back)
                "color" | "icon" => match crate::present::badge::setting_of(&format!("project.{act}.{id}={}", s(p, "value"))) {
                    Some((key, value)) => rpc(hub, c, "setting.set", json!({"key":key,"value":value})).await.map(|_| json!({})),
                    None => Err(err("value: a tint or an icon of the list")),
                },
                // Pick again: the hub's model picks the icon (and maybe the tint) anew; the person's choice is cleared
                "pick" => rpc(hub, c, "project.pick", json!({"project":id})).await.map(|_| json!({})),
                _ => Err(err("action: rename, color, icon, pick or remove")),
            }
        }
        "badge.list" => Ok(crate::present::badge::list()),
        "accounts.page" | "accounts.usage" | "account.view" | "account.act" => Box::pin(accounts(hub, c, m, p)).await.map(|v| if is_browser { for_browser(v) } else { v }),
        "search" => Box::pin(search(hub, p)).await,
        // find in a thread (Ctrl+F on the desktop): every message with every word, oldest first, for next and previous
        "find" => { let th = s(p, "thread"); if !known_thread(&*hub.model().await, th) { return Some(Err(err("unknown thread"))) }
            if s(p, "q").len() > 256 { return Some(Err(err("The search is too long."))) }
            let mut r = crate::session::search::find_for(hub, th, s(p, "q")).await;
            if let Some(a) = r["matches"].as_array_mut() { for h in a { if let Some(t) = h["at"].as_u64() { h["at"] = json!(ms(t)) } } }
            Ok(r) }
        "history.list" => Box::pin(history(hub, p)).await,
        // setup on a phone (present/onboard.rs): the hub's own step list, `step` held by the app
        "onboard.view" | "onboard.act" => {
            if onboarding_account_pick(m, p, is_browser) {
                crate::settings::accounts_hub::grant_client(&c.gen, c.client);
            }
            rpc(hub, c, m, p.clone()).await.map(|r| r["result"].clone())
        }
        "composer.complete" => Ok(super::positional::complete(hub, p).await).map(|v| if is_browser { super::webpolicy::browser_complete(v) } else { v }),
        "composer.run" => Box::pin(composer_run(hub, c, p)).await,
        // the value goes from this frame to the vault and nowhere else: no log, no message, no argv
        "secret.set" => rpc(hub, c, "secret.set", json!({"name":s(p, "name"),"value":s(p, "value"),"purpose":s(p, "purpose"),"thread":s(p, "thread")})).await.map(|_| json!({})),
        "secret.dismiss" => rpc(hub, c, "secret.dismiss", json!({"name":s(p, "name")})).await.map(|_| json!({})),
        "secret.asks" => { let th = s(p, "thread"); let asks = crate::statehost::policies().and_then(|x| x.with_state(crate::present::thread::secret_asks)).unwrap_or_default();
            Ok(json!({"asks": asks.iter().filter(|a| th.is_empty() || a.2 == th).map(|a| json!({"name":a.0,"purpose":a.1,"thread":a.2})).collect::<Vec<_>>()})) }
        "models.list" => {
            let far_link = far_link_of(p);
            let mut models = if !far_link.is_empty() {
                crate::settings::models::all_value_of(&models_info_for(hub, &far_link))
            } else {
                (*crate::settings::models::all_value()).clone()
            };
            let ent_pol = crate::enterprise::policy::state_for(&hub.cfg.home);
            if ent_pol.is_enforced() {
                if let Some(obj) = models.as_object_mut() {
                    for (prov, list) in obj.iter_mut() {
                        if let Some(arr) = list.as_array_mut() {
                            for item in arr {
                                if !item["ok"].as_bool().unwrap_or(true) { continue }
                                let mid = item["value"].as_str().unwrap_or("").to_string();
                                if let Err(denial) = ent_pol.check_llm(prov, &mid, None, "") {
                                    item["ok"] = json!(false);
                                    item["why"] = json!(denial.message);
                                }
                            }
                        }
                    }
                }
            }
            Ok(json!({"models": models}))
        }
        "thread.model" => {
            // a linked machine's thread (`<link>~<id>`) too: the request keeps its id and `rpc` sends it there (net/far.rs METHODS)
            let th = s(p, "thread"); if !known_any(hub, &*hub.model().await, th) { return Some(Err(err("unknown thread"))) }
            if s(p, "provider").is_empty() { return Some(Err(err("provider"))) }
            let runtime = s(p, "runtime");
            if !runtime.is_empty() && !RUNTIMES.contains(&runtime) { return Some(Err(err("runtime: approval-required, auto-accept-edits, auto or full-access"))) }
            // the same provider: only the model changes (thread.modes); another provider is a switch (thread.provider, a handoff between turns)
            let same = provider_now(hub, &*hub.model().await, th) == s(p, "provider");
            let (m, mut q) = set_request(p, same);
            // the model it is on already, with an effort, a speed or approvals to change: only those, so nothing that waits is held for it
            if same && q.as_object().is_some_and(|o| o.len() > 2) && thread_now(hub, th).await.is_ok_and(|t| t["model"] == q["model"]) { if let Some(o) = q.as_object_mut() { o.remove("model"); } }
            let mut r = rpc(hub, c, m, q).await;
            // a linked machine's hub may be from before effort, speed and approvals went along: each is said again by itself, the same value where it took them
            if machines::is_far(th) { for (m, q) in set_again(p, same) { if r.is_ok() { r = rpc(hub, c, m, q).await } } }
            match r { Ok(_) => thread_now(hub, th).await.map(|t| json!({"thread":t})), Err(e) => Err(e) }
        }
        "thread.picker" => Box::pin(picker(hub, p)).await,
        "keybinds.list" | "keybinds.sync" | "keybinds.set" => rpc(hub, c, m, p.clone()).await.map(result),
        "models.favorite" => rpc(hub, c, "models.favorite", p.clone()).await.map(result),
        "thread.planonce" => {
            let th = s(p, "thread"); if !known_any(hub, &*hub.model().await, th) { return Some(Err(err("unknown thread"))) }
            match rpc(hub, c, "thread.planonce", json!({"thread":th,"on":p["on"] == true})).await {
                Ok(_) => thread_now(hub, th).await.map(|t| json!({"thread":t})),
                Err(e) => Err(e),
            }
        }
        "thread.pick" => {
            // this hub's thread or a linked machine's (its picks go there: `rpc`, net/far.rs METHODS; its account is chosen on its own machine, the router says so)
            let (th, value) = (s(p, "thread"), s(p, "value")); if !known_any(hub, &*hub.model().await, th) { return Some(Err(err("unknown thread"))) }
            let r = match s(p, "action") {
                a @ ("model" | "effort" | "speed" | "provider" | "runtime" | "interaction") => { let (m, q) = pick_request(a, th, value); rpc(hub, c, m, q).await }
                // the account the thread runs on: the desktop's accounts.select, as the binding is now
                "account" => {
                    let (profile, epoch) = value.split_once('\u{1f}').map_or((value, 0), |(a, b)| (a, b.parse::<u64>().unwrap_or(0)));
                    let provider = hub.model().await.threads.get(th).map(|t| t.provider.clone()).unwrap_or_default();
                    // A native picker can be the first accounts request on a data/1 connection.
                    if !is_browser { crate::settings::accounts_hub::grant_client(&c.gen, c.client); }
                    let expected = hub.setting(&crate::settings::accounts::binding_key(th, &provider)).await.unwrap_or_default();
                    rpc(hub, c, "accounts.select", json!({"thread":th,"profile":profile,"epoch":epoch,"expected":expected})).await
                }
                "usage" => return Some(Err(err("usage rows are to read"))),
                _ => return Some(Err(err("action: model, effort, speed, provider, runtime, interaction or account"))),
            };
            match r { Ok(_) => thread_now(hub, th).await.map(|t| json!({"thread":t})), Err(e) => Err(e) }
        }
        // A browser can request an image, never a local scene path or an interactive process.
        "sexcrandr.pane" => {
            if machines::is_far(s(p, "thread")) { Ok(json!({"phase":"unavailable"})) }
            else { Box::pin(crate::agents::sexcrandr::mobile::call(hub, c.client, p)).await.map_err(err) }
        }
        "mentions.list" => Box::pin(mentions(hub, p)).await,
        // a draft's reference words (`@bot >thread %project #room &model ~machine $skill`), as a sent message's `refs`: the composer draws each as a pill
        "mentions.resolve" => { use crate::session::composer::mention as mn; let (th, text) = (s(p, "thread").to_string(), s(p, "text").to_string());
            if text.len() > 65536 { return Some(Ok(json!({"refs": []}))) }
            let mut refs = if mn::has_ref_word(&text) { crate::statehost::with_state_of(hub, |st| mn::refs_plain(st, &text)).unwrap_or_default() } else { vec![] };
            if mn::has_skill_word(&text) { refs.extend(tokio::task::spawn_blocking(move || super::skill_scope_of(&th).map(|sc| mn::skill_refs(&sc, &text)).unwrap_or_default()).await.unwrap_or_default()); }
            Ok(json!({"refs": refs})) }
        "viewer.redline" | "viewer.optimize" | "viewer.files" | "viewer.eda" | "viewer.watch" | "viewer.probe" | "viewer.resync" | "viewer.box_select" | "viewer.mech_select" | "viewer.refine" | "viewer.info" | "viewer.layers" | "viewer.refs" | "viewer.compare" | "viewer.rail" | "viewer.follow" | "viewer.layout" | "viewer.layout.act" | "files.entries" | "mech.list" | "browser" => Box::pin(viewers(hub, c, m, p, is_browser)).await?,
        // the side explorer and the editor (files/explore.rs): a file loaded with its hash, the guarded save, trash, duplicate, new file and
        // the other `files.op`s (`files.act {thread, op, path, to?, text?, base?}`), git's badges, and the OS's reveal / open on this machine
        "files.load" => rpc(hub, c, "files.op", json!({"thread":s(p, "thread"),"op":"load","path":s(p, "path"),"have":s(p, "have")})).await.map(result),
        "files.act" => { let op = s(p, "op");
            if !matches!(op, "save" | "trash" | "duplicate" | "newfile" | "mkdir" | "rename") { return Some(Err(err("op: save, trash, duplicate, newfile, mkdir or rename"))) }
            rpc(hub, c, "files.op", json!({"thread":s(p, "thread"),"op":op,"path":s(p, "path"),"to":s(p, "to"),"text":s(p, "text"),"base":s(p, "base")})).await.map(result) }
        "files.find" => rpc(hub, c, "files.list", json!({"thread":s(p, "thread"),"q":s(p, "q")})).await.map(result),
        "files.git" => rpc(hub, c, "files.git", json!({"thread":s(p, "thread"),"path":s(p, "path")})).await.map(result),
        "files.reveal" => rpc(hub, c, "files.reveal", json!({"thread":s(p, "thread"),"path":s(p, "path"),"how":s(p, "how"),"line":p["line"],"col":p["col"]})).await.map(result),
        "thread.context" | "thread.context.mcp" => rpc(hub, c, m, p.clone()).await.map(result),
        // a user entry's `restore` (Restore to before this), pressed on a paired phone and confirmed there: the hub's own request, as the window sends it
        // (agents/snapguard.rs `restore_pressed`). A browser never gets here (webpolicy.rs).
        "thread.restore" => { let th = s(p, "thread");
            if !known_any(hub, &*hub.model().await, th) { return Some(Err(err("unknown thread"))) }
            rpc(hub, c, "thread.restore", json!({"thread":th,"turn":p["turn"],"commit":s(p, "commit")})).await.map(|_| json!({})) }
        "thread.budget" => { let th = s(p, "thread"); if th.is_empty() { return Some(Err(err("thread"))) } rpc(hub, c, "thread.budget", json!({"thread":th,"action":own_word(m, s(p, "action")),"value":s(p, "value")})).await.map(|_| json!({})) }
        "thread.quota" => { let th = s(p, "thread"); if th.is_empty() { return Some(Err(err("thread"))) } rpc(hub, c, "thread.quota", json!({"thread":th,"action":own_word(m, s(p, "action"))})).await.map(|_| json!({})) }
        "thread.usage" => {
            let th = s(p, "thread");
            if th.is_empty() { return Some(Err(err("thread"))) }
            let now = crate::hub::now_ms() / 1000;
            let read = |st: &crate::state::State| {
                let u = crate::present::keys::usage(st, th, now);
                let combo = crate::present::keys::combo_of(st, th, now);
                (u, combo)
            };
            let (usage, combo) = crate::statehost::with_state_of(hub, read)
                .or_else(|| crate::statehost::policies().and_then(|p| p.with_state(read)))
                .unwrap_or_else(|| (Value::Null, Value::Null));
            Ok(json!({"thread": th, "usage": usage, "combo": combo}))
        }
        "kicad.blood.install" => {
            let version = s(p, "version");
            if p["consent"] != true || !crate::files::kicad::install::blood_package().is_some_and(|bp| bp.version == version && crate::files::kicad::install::is_blood_package(bp)) {
                Err(err("Choose a Backplane-eCAD version and confirm the installation."))
            } else {
                crate::files::kicad::install::install_version(hub, true, Some(version)).await.map(|_| json!({"started":true})).map_err(|e| err(e))
            }
        }
        "kicad.install.cancel" => {
            let cancelled = crate::files::kicad::install::cancel(hub).await;
            Ok(json!({"cancelled": cancelled}))
        }
        "limits.get" => {
            // Use the same confirmation, progress and rollback actions as native Settings.
            let blood = if p["labs"] == true || p["editors"] == true {
                use crate::files::kicad::install;
                let home = hub.cfg.home.clone();
                let info = hub.info_arc();
                let (legacy, installed, package) = tokio::task::spawn_blocking(move ||
                    (install::legacy_on_disk(&home), install::blood_on_disk(&home), install::blood_package())
                ).await.unwrap_or_default();
                let progress: Value = serde_json::from_str(s(&info, "kicad.install")).unwrap_or_default();
                let running = progress["state"] == "running" && package.is_some_and(|bp| progress["version"] == bp.version);
                let read = |st: &crate::state::State| {
                    let row = |session: Value| crate::present::settings::blood_try_row(
                        st, &session, &info, package, legacy.as_deref(), installed.as_deref(), install::OFFER_BLOOD);
                    let mut view = row(json!({}))?;
                    // Editors shows the active runtime and optional rollback only.
                    let cli = std::path::Path::new(s(&info, "kicad.cli")).file_name().and_then(|n| n.to_str());
                    // Regular KiCad chosen: Go back is taking effect, or it is gone from disk and the row offers Backplane-eCAD again.
                    let active = (matches!(cli, Some("blood-kicad-cli" | "blood-kicad-cli.exe"))
                        || install::is_blood_version(s(&info, "kicad.package_version")))
                        && st.settings.get("kicad.engine").map(String::as_str) != Some("legacy");
                    if p["labs"] != true && !active { return None }
                    view["active"] = json!(active);
                    view["running"] = json!(running);
                    if view["buttons"][0]["action"] == "kicad-blood-ask" {
                        view["confirmation"] = row(json!({"drafts":{"@kblood":"ask"}}))?;
                    }
                    Some(view)
                };
                crate::statehost::with_state_of(hub, read)
                    .or_else(|| crate::statehost::policies().and_then(|p| p.with_state(read))).flatten()
            } else { None };
            let cli = if p["editors"] == true {
                let root = root_of(hub, s(p,"thread")).await.unwrap_or_default();
                let configured = hub.setting("tscircuit.path").await.unwrap_or_default();
                let home = hub.cfg.home.clone();
                let info = hub.info_arc();
                tokio::task::spawn_blocking(move || {
                    let status = crate::files::kicad::project::cli_status(&home, std::path::Path::new(&root), &configured);
                    crate::present::settings::tsci_status(&status, &info)
                }).await.ok()
            } else { None };
            let budget_default = setting_of(crate::agents::budget::DEFAULT_KEY);
            let quota_five_hour = setting_of(crate::agents::quota::FIVE_HOUR_KEY);
            let quota_weekly = setting_of(crate::agents::quota::WEEKLY_KEY);
            let tz = setting_of("person.tz");
            let tz_auto = {
                let d = setting_of("person.tz.device");
                if !d.is_empty() { d } else { setting_of("tz.machine") }
            };
            Ok(json!({
                "blood": blood,
                "kicadCodeSupported": crate::agents::mcp::pilot::SUPPORTED,
                "kicadCode": setting_of(crate::agents::mcp::kicad_code::SETTING) == "on" && crate::agents::mcp::pilot::SUPPORTED,
                "bloodroute": crate::files::kicad::bloodroute::view(&hub.cfg.home, setting_of(crate::files::kicad::bloodroute::SETTING) == "on", &json!(*hub.info_arc())),
                "kicadEngine": setting_of("kicad.engine"), "edaBackend": setting_of("eda.backend"), "tscircuitCli": cli,
                "budgetDefault": budget_default,
                "quotaFiveHour": quota_five_hour,
                "quotaWeekly": quota_weekly,
                "timeZone": tz,
                "timeZoneAuto": tz_auto,
                "voiceAutoSend": setting_of(crate::voice::AUTO_SEND) != "off",
            }))
        }
        "limits.set" => {
            let (key, val) = (s(p, "key"), s(p, "value"));
            match limits_set_request(key, val) {
                Ok((method, params, stored)) => rpc(hub, c, method, params).await.map(|_| {
                    if key == crate::voice::AUTO_SEND {
                        if let Some(voice) = hub.voice_service.get() { voice.auto_send_changed(); }
                    }
                    json!({"key": key, "value": stored})
                }),
                Err(e) => Err(err(e)),
            }
        }
        // Phone and web tabs read the paired hub's account. Forward only the operation,
        // never a caller-supplied machine, token, mutation or file destination.
        "enterprise" => {
            let op = s(p, "op");
            if webpolicy::policy(m, p) != webpolicy::Policy::Passive {
                Err(err("Enterprise operation unavailable on this connection"))
            } else {
                rpc(hub, c, m, json!({"op":op})).await.map(|r| r["result"].clone())
            }
        }
        "privacy.ids" => rpc(hub, c, m, p.clone()).await.map(|r| r["result"].clone()),
        "voice.start" | "voice.stop" | "voice.act" | "voice.view" | "voice.key" | "voice.page" | "voice.page.act" | "voice.always" => Box::pin(voice(hub, c, m, p)).await,
        "machines.page" | "machines.page.act" | "devices.page" | "devices.page.act" | "notify.page" | "notify.page.act" | "ring.list" | "ring.get" | "ring.search" | "ring.hear" | "ring.send" | "ring.setup" | "ring.page" | "ring.page.act" | "mcp.page" | "mcp.page.act" | "skill.page" | "skill.page.act" | "browser.page" | "browser.page.act" | "sandbox.page" | "sandbox.page.act" | "sandbox.thread" => {
            rpc(hub, c, m, p.clone()).await.map(|mut r| { if let Some(o) = r.as_object_mut() { for k in ["t", "id", "ok"] { o.remove(k); } } r })
        }
        "viewer.diff" | "viewer.review" | "viewer.hunk" | "viewer.git" | "review.page" | "review.tick" | "review.comment" | "review.code" | "review.list" => review_boxed(hub, c, m, p).await?,
        "thread.work" => Ok(json!({"thread":s(p, "thread"),"subs":work_now(hub, s(p, "thread")).await})),
        // feature "subview": one subagent's own timeline (present/panels.rs `sub_view`), opened from its fold row's `tool.sub` or its Subagents row's `key`
        "thread.sub" => { let (th, k) = (s(p, "thread"), s(p, "key")); if th.is_empty() || k.is_empty() { return Some(Err(err("thread and key"))) }
            let view = hub.sub_view_for(th, k).await;
            // `have`: by parts, as a `parts:1` subscription pushes them (data/open.rs `sub_parts`)
            if let Some(h) = p.get("have").and_then(Value::as_object) { let mut held: HashMap<String, String> = h.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect();
                return Some(Ok(super::open::sub_parts(th, k, &view, &mut held))) }
            Ok(json!({"thread":th,"key":k,"view":view})) }
        // feature "queue": what waits for the agent, the desktop's strip over the composer (session/composer.rs `queue_json`): `thread.queue {thread}` → `{rows, more}`;
        // `queue.act {thread, action, value}` → `{}` presses a row's button as the row names it (q-steer, q-remove, q-up, q-resume); q-edit takes the message out of the queue
        // and answers `{text}`, for the app to put back into the draft
        "thread.queue" => { let th = s(p, "thread"); if th.is_empty() { return Some(Err(err("thread"))) } Ok(queue_now(th)) }
        "queue.act" => { let (th, v) = (s(p, "thread"), s(p, "value")); let (msg, rest) = v.split_once('\u{1f}').unwrap_or((v, "")); match s(p, "action") {
            "q-steer" => rpc(hub, c, "queue.steer", json!({"thread":th,"msg":msg})).await.map(|_| json!({})),
            "q-remove" => rpc(hub, c, "queue.remove", json!({"thread":th,"msg":msg})).await.map(|_| json!({})),
            "q-edit" => {
                let text = queued_text(hub, th, msg).unwrap_or_else(|| rest.to_string());
                rpc(hub, c, "queue.remove", json!({"thread":th,"msg":msg})).await.map(|_| json!({"text":text}))
            }
            "q-up" => match rest.parse::<u64>() { Ok(to) => rpc(hub, c, "queue.move", json!({"thread":th,"msg":msg,"to":to})).await.map(|_| json!({})), Err(_) => Err(err("q-up: <msg>\u{1f}<place>")) },
            "q-resume" => rpc(hub, c, "queue.resume", json!({"thread":th})).await.map(|_| json!({})),
            // a message that has not reached the thread's machine: out of the hub's outbox (o-edit answers its text for the draft)
            "o-remove" => rpc(hub, c, "outbox.remove", json!({"of":th,"msg":msg})).await.map(|_| json!({})),
            "o-edit" => rpc(hub, c, "outbox.remove", json!({"of":th,"msg":msg})).await.map(|r| json!({"text":r["result"]["text"]})),
            _ => Err(err("action: q-steer, q-remove, q-edit, q-up, q-resume, o-edit or o-remove")) } }
        "outbox.remove" => rpc(hub, c, "outbox.remove", p.clone()).await.map(|r| r["result"].clone()),
        // feature "buy": Buy it on the phones. `thread.buy {thread}` → `{buy}`: null, or the button the desktop's header shows (present/ready.rs `header`, from the hub's own
        // `fab.look` card) as `{label, tip}`; `order.buy {thread}` → `{thread}`: the buy thread made (or the one just made by another press), for the app to open
        // `thread.buy {project}` → `{buy}` with `thread`: Buy it on the project's page, the same button for the thread the hub buys from (`fab.look {project}` → `buy`,
        // present/ready.rs `page_button`); the app sends that thread to `order.buy`
        // feature "projectcard": the top of a project's page on the phones, as the desktop's project page opens: `project.card {project}` → `{goal, boards}`, the
        // goal from `.backplane/intent.md` and the board names (file stems), from the hub's own `fab.look` card
        "project.card" => { let pr = s(p, "project"); if pr.is_empty() { return Some(Err(err("project"))) }
            let card = rpc(hub, c, "fab.look", json!({"project":pr})).await.map(|r| r["result"].clone()).unwrap_or(Value::Null);
            Ok(project_card(&card)) }
        // feature "projecthome": a project's home page for the browser, as the desktop's opens (`project.home` and `fab.look {project}` there): `project.home {project}` →
        // `{project, root, intent, parts, boards, mech, leadDays, warnings}` (`project_home` below); nothing is priced or bought from it
        "project.home" => { let pr = s(p, "project"); if pr.is_empty() { return Some(Err(err("project"))) }
            // a linked machine's project is read there; this hub's own from its folder, as the desktop's request reads it (commands/mod.rs)
            let snap = if pr.contains('~') { match rpc(hub, c, "project.home", json!({"project":pr})).await { Ok(r) => r["result"].clone(), Err(e) => return Some(Err(e)) } } else {
                let root = { let m = hub.model().await; m.projects.get(pr).filter(|x| !x.removed).map(|x| x.root.clone()).unwrap_or_default() };
                if root.is_empty() { return Some(Err(err("Choose an existing project."))) }
                // the files only: the page draws no git rows, so no `git log` or `gh pr list` runs for it
                // (an unreadable folder puts its error inside the snapshot)
                crate::commands::home::read_plain(&root, &json!({"project":pr})).await };
            // Phones read only the goal and board list. Preserve their empty page when the folder is gone.
            if is_browser {
                if let Some(why) = snap["error"].as_str().filter(|s| !s.is_empty()) { return Some(Err(err(why))) }
            }
            let card = rpc(hub, c, "fab.look", json!({"project":pr})).await.map(|r| r["result"].clone()).unwrap_or(Value::Null);
            Ok(project_home(pr, &snap, &card)) }
        "thread.buy" if s(p, "thread").is_empty() && !s(p, "project").is_empty() => {
            let card = rpc(hub, c, "fab.look", json!({"project":s(p, "project")})).await.map(|r| r["result"].clone()).unwrap_or(Value::Null);
            let b = &card["buy"];
            Ok(json!({"buy": if b.is_object() {
                let mut out = json!({"label":b["label"],"tip":b["tip"],"thread":b["value"]});
                let lead = b["lead_days"].as_u64().unwrap_or(0);
                if lead > 0 { out["lead_days"] = json!(lead); }
                if let Some(w) = b["estimate_warnings"].as_str().filter(|w| !w.is_empty()) { out["estimate_warnings"] = json!(w); }
                out
            } else { Value::Null }})) }
        "thread.buy" => { let th = s(p, "thread"); if th.is_empty() { return Some(Err(err("thread"))) }
            let card = rpc(hub, c, "fab.look", json!({"thread":th})).await.map(|r| r["result"].clone()).unwrap_or(Value::Null);
            let sess = crate::present::ready::keep(&card).unwrap_or(json!({}));
            let b = crate::statehost::policies().and_then(|q| q.with_state(|st| crate::present::ready::header(st, th, &sess))).flatten();
            Ok(json!({"buy": b.map_or(Value::Null, |b| {
                let mut out = json!({"label":b["label"],"tip":b["tip"]});
                let lead = b["lead_days"].as_u64().unwrap_or(0);
                if lead > 0 { out["lead_days"] = json!(lead); }
                if let Some(w) = b["estimate_warnings"].as_str().filter(|w| !w.is_empty()) { out["estimate_warnings"] = json!(w); }
                out
            })})) }
        "order.buy" => { let th = s(p, "thread"); if th.is_empty() { return Some(Err(err("thread"))) }
            rpc(hub, c, "order.buy", json!({"thread":th})).await.map(|r| json!({"thread":r["thread"]})) }
        "order.cancel" => { let th = s(p, "thread"); if th.is_empty() { return Some(Err(err("thread"))) }
            let mut q = json!({"thread":th});
            let reason = s(p, "reason");
            if !reason.is_empty() { q["reason"] = json!(reason); }
            rpc(hub, c, "order.cancel", q).await.map(|r| json!({"thread":r["thread"],"cancelled":r["cancelled"],"pending":r["pending"]==true,"closed_asks":r["closed_asks"]})) }
        // feature "fabprofile": the project's fab profile (fab/mod.rs Fab.view), the same the desktop and the agents' fab_profile read; `action` get, pick or seen
        // feature "plan": the routing plan's person-side calls (plan/mod.rs): approve, steer/update, stop routing, verify, focus an item, read board geometry, or toggle plan-before-routing
        "plan.approve" | "plan.update" | "plan.stop" | "plan.resume" | "plan.verify" | "plan.focus" | "plan.get" | "plan.enable" | "plan.seed" => {
            if m != "plan.enable" && s(p, "pro").is_empty() && s(p, "path").is_empty() {
                return Some(Err(err("pro (the project's .kicad_pro)")))
            }
            match if is_browser { sanitize_browser_plan_params(hub, m, p).await } else { Ok(p.clone()) } {
                Ok(q) => rpc(hub, c, m, q).await.map(|r| json!({"result": r["result"]})),
                Err(e) => Err(e),
            }
        }
        // A large scene can carry a million polygon vertices. Move the result out of the RPC envelope.
        "kicad.blood.scene" | "kicad.blood.edit" | "kicad.blood.takeover" | "kicad.blood.review_focus" => {
            rpc(hub, c, m, p.clone()).await.map(|mut r| r["result"].take())
        }
        // feature "mgmt": the management panels (docs/MANAGEMENT.md) and the design checks, the same calls the desktop makes; a BOM edit from the
        // phone is the person's, as the desktop's (kicad/bomedit.rs)
        "mgmt.watch" | "mgmt.panel" | "mgmt.bom.edit" | "mgmt.bom.alts" | "mgmt.bom.search" | "mgmt.bom.recheck" | "mgmt.life.part" | "kicad.checks.watch" | "kicad.checks.list" | "kicad.checks.run" | "kicad.checks.focus" | "kicad.checks.fix" => {
            rpc(hub, c, m, p.clone()).await.map(|r| if r["result"].is_null() { let mut r = r; if let Some(o) = r.as_object_mut() { for k in ["t", "id", "ok"] { o.remove(k); } } r } else { r["result"].clone() })
        }
        "fab.profile" => { let (th, pr) = (s(p, "thread"), s(p, "project")); if th.is_empty() && pr.is_empty() { return Some(Err(err("thread or project"))) }
            rpc(hub, c, "fab.profile", p.clone()).await.map(|r| json!({"profile":r["result"]})) }
        "locks.list" => Ok(json!({"locks":locks_now(hub).await})),
        // a row's button, as the row names it (present/panels.rs)
        "work.act" => { let (th, v) = (s(p, "thread"), s(p, "value")); match s(p, "act") {
            "lock-release" => rpc(hub, c, "lock.release", json!({"thread":th,"name":v})).await.map(|_| json!({})),
            "lock-cancel" => rpc(hub, c, "lock.cancel", json!({"thread":th,"name":v})).await.map(|_| json!({})),
            "work-cancel" => rpc(hub, c, "work.cancel", json!({"thread":th,"id":v})).await.map(|_| json!({})),
            "task-stop" => rpc(hub, c, "task.stop", json!({"thread":th,"id":v})).await.map(|_| json!({})),
            _ => Err(err("act: lock-release, lock-cancel, work-cancel or task-stop")) } }
        // feature "star": the GitHub star suggestion. `star.offer` → `{offer}` (null, or {token,text,url,label,repo,why}) on (re)connect; a `{"t":"star","offer"}` frame shows it
        // (to this socket, at the fifth prompt) or hides it (every socket, once decided); `star.nudge {token, action: open|dismiss|later}` → `{}`
        "star.offer" => rpc(hub, c, "star.offer", json!({})).await.map(|r| r["result"].clone()),
        "star.nudge" => rpc(hub, c, "star.nudge", json!({"token":s(p, "token"),"action":s(p, "action")})).await.map(|_| json!({})),
        // the one-time telemetry notice (settings/telemetry.rs): asked on (re)connect; "shown" once it is drawn, "close", "off"
        "telemetry.notice" => rpc(hub, c, "telemetry.notice", json!({})).await.map(|r| r["result"].clone()),
        "telemetry.notice.act" => rpc(hub, c, "telemetry.notice.act", json!({"token":s(p, "token"),"action":s(p, "action")})).await.map(|_| json!({})),
        "bots.list" => Ok(crate::bots::api::directory(hub).await),
        // feature "cats": a bot's cat drawn as the desktop draws it. `cat.rig {look?, name?, color?, mood?}` → `{look, color, parts, presets}`: the rig
        // (Cat.swift / Cat.kt draw it) of a look (a `bots.list` row's) or of the look a name gives (a name being typed), its fur in `color`;
        // `presets` the colours Settings offers ({name, color}). `bot.cat {bot?, name?, color?, look?, auto?, shuffle?}` → `{}`: renames, colours ("" the
        // coat's own), picks a look (`look`, or `shuffle: true`: Different cat, the next one) or gives it back to the name (`auto: true`); `bot` left out is the uberbot (a bot of this hub)
        "cat.rig" => { let mut a = crate::bots::catrig::answer(p);
            a["presets"] = json!(crate::bots::cat::PRESETS.iter().map(|(n, c)| json!({"name": n, "color": crate::bots::cat::color_hex(*c)})).collect::<Vec<_>>()); Ok(a) }
        // Create Uberbot: `bot.create {name?, color?, look?}` → `{bot}`: this hub's uberbot, when it has none; a blank name is the first free default
        "bot.create" => {
            // asked of the bots' own fold: `hub.setting` reads SettingSet lines, and an uberbot is an UberSet
            let bots = crate::bots::api::of(hub).map(|b| b.clone());
            if let Some(b) = bots { let w = b.world_read().await; let u = w.setting("uber.bot", ""); if !u.is_empty() && w.live(&u) { return Some(Err(err("This hub has an uberbot already."))) } }
            let name = match s(p, "name").trim() { "" => match crate::statehost::policies().and_then(|x| x.with_state(crate::present::onboard_uber::free_default)) { Some(n) => n, None => crate::present::onboard_uber::DEFAULT_NAME.into() }, n => n.to_string() };
            let mut q = json!({"name": name, "color": s(p, "color")});
            if let Some(l) = p["look"].as_u64() { q["look"] = json!(l) }
            // made, then made the uberbot: the answer waits for both, so the lists read next have it in its place
            let bot = match rpc(hub, c, "bots.create", q).await { Ok(r) => r["bot"].clone(), Err(e) => return Some(Err(e)) };
            rpc(hub, c, "bots.uber", json!({"bot": bot})).await.map(|_| json!({"bot": bot}))
        }
        "bot.cat" => {
            let bot = if s(p, "bot").is_empty() { hub.setting("uber.bot").await.unwrap_or_default() } else { s(p, "bot").to_string() };
            if bot.is_empty() || bot.contains('~') { return Some(Err(err("bot (one of this hub; none: the uberbot, and this hub has none)"))) }
            let mut q = json!({"bot": bot});
            for k in ["name", "color", "look", "auto"] { if let Some(v) = p.get(k).filter(|v| !v.is_null()) { q[k] = v.clone() } }
            // Different cat: the next coat after the one it has (bots/cat.rs `shuffled`), so the app needs no cat arithmetic of its own
            if p["shuffle"] == true { let w = crate::bots::api::of(hub).map(|b| b.clone()); let now = match w { Some(b) => b.world_read().await.bot(&bot).map(|x| x.look), None => None };
                match now { Some(l) => q["look"] = json!(crate::bots::cat::shuffled(l)), None => return Some(Err(err("no such bot"))) } }
            rpc(hub, c, "bots.edit", q).await.map(|_| json!({})) }
        // feature "swarm" (docs/SWARM.md): the hub's own swarm.* requests; a swarm is a room, its member threads carry `swarm` (the room) and a project's list shows the swarm once
        // times are unix ms here, as everywhere in data/1 (the hub's own requests answer seconds)
        "swarm.list" | "swarm.get" | "swarm.act" | "swarm.create" => rpc(hub, c, m, p.clone()).await.map(|r| { let mut v = r["result"].clone();
            for x in v["posts"].as_array_mut().into_iter().flatten() { if let Some(t) = x["at"].as_u64() { x["at"] = json!(t * 1000) } }
            for x in v["swarms"].as_array_mut().into_iter().flatten() { if let Some(t) = x["last"].as_u64() { x["last"] = json!(t * 1000) } }
            v }),
        "swarm.post" => {
            let mut q = p.clone(); if safe_id(s(p, "clientId")) && !s(p, "clientId").is_empty() { q["msg"] = p["clientId"].clone() } rpc(hub, c, "swarm.post", q).await.map(|_| json!({})) }
        "bot.say" => {
            let (bot, text) = (s(p, "bot"), s(p, "text")); if text.trim().is_empty() { return Some(Err(err("empty message"))) }
            if crate::session::composer::word_of(text).is_some() {return Some(Err(err("Run this command from the composer. Nothing was sent.")))}
            let mut q = json!({"bot":bot,"text":text}); if safe_id(s(p, "clientId")) && !s(p, "clientId").is_empty() { q["msg"] = p["clientId"].clone() }
            rpc(hub, c, "bots.say", q).await.map(|_| json!({}))
        }
        // who does a bot's long work (a `bots.list` row with `mode`): "coordinator" hands it to threads of its own, "worker" does it in its chat
        "bot.mode" => { let bot = s(p, "bot"); if bot.is_empty() || bot.contains('~') { return Some(Err(err("bot (one of this hub)"))) }
            rpc(hub, c, "bots.edit", json!({"bot":bot,"mode":s(p, "mode")})).await.map(|_| json!({})) }
        // Delete bot (a `bots.list` row with `delete`: a bot of this hub that is not the uberbot); the app asks first. Its chat stops (`bots.delete`)
        "bot.delete" => { let bot = s(p, "bot"); if bot.is_empty() || bot.contains('~') { return Some(Err(err("bot (one of this hub)"))) }
            rpc(hub, c, "bots.delete", json!({"bot":bot})).await.map(|_| json!({})) }
        // Delete room (a `bots.list` room with `delete`: one of this hub's); the app asks first
        "room.delete" => { let room = s(p, "room"); if !crate::bots::api::room_deletable(hub, room).await { return Some(Err(err("room (one of this hub)"))) }
            rpc(hub, c, "bots.room_delete", json!({"room":room})).await.map(|_| json!({})) }
        // a bots' exchange (`ephemeral`) is never in bots.list; opened by a link it reads like any room, and `keep` says the page offers Keep this room (`room.keep`)
        "room.posts" => match crate::bots::api::room_posts_status(hub, s(p, "room"), limit_of(p, 40, 200)).await {
            crate::bots::api::RoomPostsStatus::Found(mut x) => { for q in x.iter_mut() { let c = crate::md::copy::spans(q["text"].as_str().unwrap_or("")); if !c.is_empty() { q["copy"] = json!(c) } }
                let (eph, closed) = crate::bots::api::room_life(hub, s(p, "room")).await.unwrap_or_default(); Ok(json!({"posts":x,"ephemeral":eph,"closed":closed,"keep":eph && !s(p, "room").contains('~')})) }
            crate::bots::api::RoomPostsStatus::Deleted => Err(json!({"message": "unknown room", "errorCode": "ROOM_DELETED"})),
            crate::bots::api::RoomPostsStatus::Missing => Err(err("unknown room")) },
        "room.keep" => rpc(hub, c, "bots.room_keep", json!({"room":s(p, "room")})).await.map(|_| json!({})),
        "room.post" => {
            let mut q = json!({"room":s(p,"room"),"text":s(p,"text")});
            if let Some(a) = p.get("attachments") { q["attachments"] = a.clone() } if safe_id(s(p, "clientId")) && !s(p, "clientId").is_empty() { q["msg"] = p["clientId"].clone() }
            rpc(hub, c, "bots.post", q).await.map(|_| json!({}))
        }
        // feature "delete": one message of a thread or a bot chat (the person's or the agent's), or one post of a room. The app asks first; the hub says why not
        // (a reply still being written, a message of the running turn). Open threads then hear `entry.removed`, the lists `room.post.removed`.
        "message.delete" => rpc(hub, c, "message.delete", json!({"thread":s(p, "thread"),"msg":s(p, "id")})).await.map(|_| json!({})),
        "room.post.delete" => rpc(hub, c, "message.delete", json!({"room":s(p, "room"),"post":s(p, "id")})).await.map(|_| json!({})),
        "push.ack" => {
            let id = s(p, "id");
            if id.is_empty() { return Some(Err(err("missing id"))) }
            let acked = p.get("acked").and_then(Value::as_bool).unwrap_or(true);
            let v = if acked { "1" } else { "" };
            for part in id.split(',').filter(|s| !s.is_empty()) {
                let k = crate::present::mailpush::ack_key(part);
                if let Err(e) = rpc(hub, c, "setting.set", json!({"key": k, "value": v})).await {
                    return Some(Err(e));
                }
            }
            Ok(json!({}))
        }
        "push.ack_all" => {
            let th = s(p, "thread");
            if th.is_empty() { return Some(Err(err("missing thread"))) }
            let k = crate::present::mailpush::ack_all_key(th);
            let now = (now_ms() / 1000).to_string();
            rpc(hub, c, "setting.set", json!({"key": k, "value": now})).await.map(|_| json!({}))
        }
        "blender.runtime" => crate::agents::blender::runtime::request(hub,p).await.map_err(|e|err(e.to_string())),
        "solidcraft.web.status" => {
            let home = hub.cfg.home.clone();
            Ok(tokio::task::spawn_blocking(move || crate::solidcraft::web::status_json(&home)).await.unwrap_or_else(|_| json!({"installed": false})))
        }
        "solidcraft.web.install" => crate::solidcraft::web::install(hub, p["consent"] == true).await.map_err(|e| err(e)),
        _ => return None,
    })
}

/// `thread.budget` and `thread.quota` take the word of the hub's own button (`budget-raise`) as well as their own (`raise`).
fn own_word<'a>(m: &str, word: &'a str) -> &'a str { crate::session::thread_actions::pause_word(word).map_or(word, |(of, own)| if of == m { own } else { word }) }

async fn thread_act(hub: &Arc<Hub>, c: &mut Conn, p: &Value) -> Result<Value, Value> {
    let (th, act) = (s(p, "thread"), s(p, "action"));
    if !known_any(hub, &*hub.model().await, th) { return Err(err("unknown thread")) }
    if act == "fork" {
        let source = thread_now(hub, th).await?;
        let reply = rpc(hub, c, "thread.fork", json!({"thread":th})).await?;
        let id = reply["thread"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| err("no thread was made"))?;
        if machines::is_far(id) {
            let snap = { let g = hub.model().await; ThreadSnap::capture(hub.store.path(), &g, id) };
            return Ok(json!({"thread":far_made_from_snap(hub, snap.as_ref(), id, s(&source, "project"), &format!("Fork: {}", s(&source, "title")))}));
        }
        return thread_now(hub, id).await.map(|t| json!({"thread":t}));
    }
    if act == "rename" {
        if s(p, "title").trim().is_empty() { return Err(err("title")) }
        rpc(hub, c, "thread.rename", json!({"thread":th,"title":s(p, "title")})).await?;
    } else if act == "reparent" {
        // under another thread of its project; the hub's own check refuses a cycle, another project or a dead parent
        if s(p, "parent").is_empty() { return Err(err("parent")) }
        rpc(hub, c, "thread.reparent", json!({"thread":th,"parent":s(p, "parent")})).await?;
    } else if act == "move_project" {
        if s(p, "project").is_empty() { return Err(err("project")) }
        rpc(hub, c, "thread.move_project", json!({"thread":th,"project":s(p, "project")})).await?;
    } else if act == "file" || act == "unfile" {
        // the thread menu's Move to folder… and Remove from folder (sections.rs `thread-file`); the menu's own row carries no folder, its choices do
        let folder = if act == "file" { s(p, "folder") } else { "" };
        if act == "file" && folder.is_empty() { return Err(err("Choose the folder in the desktop app: this app cannot do it yet.")) }
        super::side_act(hub, c, "thread-file", &format!("{th}\u{1f}{folder}"), if act == "file" { "This thread cannot go in that folder. The folder must be in the thread's project, and the thread must not be pinned." } else { "This thread cannot be taken out of its folder here." }).await?;
    } else if THREAD_ACTS.contains(&act) {
        rpc(hub, c, &format!("thread.{act}"), json!({"thread":th})).await?;
        if act == "delete" { return Ok(json!({})) }
    } else { return Err(err("action: pin, unpin, settle, unsettle, archive, unarchive, delete, detach, back, reparent, rename, fork, file, unfile or move_project")) }
    thread_now(hub, th).await.map(|t| json!({"thread":t}))
}

async fn search(hub: &Arc<Hub>, p: &Value) -> Result<Value, Value> {
    let q = s(p, "q").trim().to_lowercase(); let lim = limit_of(p, 30, 100); let arch = p["archived"] == true;
    if q.is_empty() { return Ok(json!({"threads":[],"projects":[]})) }
    let asks = open_ask_counts(hub);
    let words = crate::session::search::words(&q);
    // Fast path: query PebbleIndex in policy State (zero 7,500-thread scan under hub.model().await)
    // Rank threads identically to GPUI's `present::sections::jump` (needs/running first, then newest activity).
    let indexed = crate::statehost::policies().and_then(|pol| pol.with_state(|st| {
        // the words as they stand together, then the titles that have every one of them somewhere, as the desktop's search does
        let mut held = std::collections::HashSet::new();
        let apart = if words.iter().any(|w| *w != q) { st.pebble.search_titles(&words, arch, usize::MAX) } else { vec![] };
        let mut ranked: Vec<(u8, u8, u64, String)> = st.pebble.search_threads_with_project(&q, arch, usize::MAX)
            .into_iter().chain(apart).filter(|t| held.insert(t.id.as_str()))
            .filter_map(|t| {
                let id = t.id.as_str();
                if crate::state::visible::swarm_member(st, id) || st.pebble.is_bot_thread(id) { return None }
                let w = crate::present::sections::status(st, id);
                let pinned = st.threads.get(id).map_or(false, |th| th.pinned);
                let prefix = if t.title_lower.starts_with(&q) { 0u8 } else { 1u8 };
                let rank = if w == "needs" { 0 } else if crate::state::visible::visible_word(w, pinned) { 1 } else { 3 };
                Some((prefix, rank, t.activity.max(t.created), t.id.clone()))
            })
            .collect();
        ranked.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(b.2.cmp(&a.2)).then(a.3.cmp(&b.3)));
        ranked.truncate(lim);
        let tids: Vec<String> = ranked.into_iter().map(|(_, _, _, id)| id).collect();
        let pids: Vec<String> = st.pebble.query_projects(&q, lim).into_iter().map(|x| x.id.clone()).collect();
        (tids, pids)
    }));
    let (tids, pids, snaps, projs, proj_titles) = {
        let g = hub.model().await;
        let (tids, pids) = match indexed {
            Some((tids, pids)) => (tids, pids),
            None => {
                let mut ts: Vec<(u64, String)> = g.threads.iter()
                    .filter(|(i, t)| !t.deleted && !crate::state::is_mail_run_id(i) && (arch || !t.archived) && (contains(&t.title, &q) || { let l = t.title.to_lowercase(); words.iter().all(|w| l.contains(w.as_str())) } || (t.project != crate::sidebar::SCRATCH && !crate::sidebar::is_chats(&t.project) && g.projects.get(&t.project).map_or(false, |x| contains(&x.title, &q)))))
                    .map(|(i, t)| (ms(t.activity.max(t.created)), i.clone())).collect();
                ts.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                let tids: Vec<String> = ts.into_iter().map(|(_, i)| i).collect();
                let mut pids: Vec<String> = g.projects.iter().filter(|(_, x)| !x.removed && (contains(&x.title, &q) || contains(&x.root, &q))).map(|(i, _)| i.clone()).collect();
                pids.truncate(lim);
                (tids, pids)
            }
        };
        let mut tids = tids;
        tids.truncate(lim);
        let snaps = ThreadSnap::capture_many(hub.store.path(), &g, tids.iter().map(String::as_str));
        let projs = capture_projects(&g);
        let proj_titles: HashMap<String, String> = g.projects.iter().map(|(id, p)| (id.clone(), p.title.clone())).collect();
        (tids, pids, snaps, projs, proj_titles)
    };
    let tids: Vec<String> = tids.into_iter().filter(|i| !run_hidden(i)).collect();
    let with_proj_title = |mut row: Value| -> Value {
        let pid = row["project"].as_str().unwrap_or("");
        let ptitle = if pid == crate::sidebar::CHATS || pid == crate::sidebar::SCRATCH {
            crate::sidebar::CHATS_TITLE
        } else {
            proj_titles.get(pid).map(String::as_str).unwrap_or("")
        };
        if !ptitle.is_empty() { row["projectTitle"] = json!(ptitle); }
        row
    };
    let batch = ThreadRowBatch::build(hub, &tids);
    let threads: Vec<Value> = tids.iter().filter_map(|i| snaps.get(i).map(|s| with_proj_title(thread_json_batched_from_snap(hub, i, s, &asks, &batch)))).collect();
    let projects: Vec<Value> = pids.iter().filter_map(|i| project_json_from_snap(&projs, i, &asks)).collect();
    // what was said: the messages with every word (the desktop palette's `thread.search`); `thread` keeps one thread's ("Search in thread")
    let messages = if p["messages"] == false { json!([]) } else { crate::session::search::search_for(hub, s(p, "q"), s(p, "thread"), limit_of(p, 20, 60)).await["hits"].clone() };
    // times are unix ms on this protocol (the palette's hits say seconds)
    let messages = match messages { Value::Array(a) => Value::Array(a.into_iter().map(|mut h| { if let Some(t) = h["at"].as_u64() { h["at"] = json!(ms(t)) } h }).collect()), v => v };
    Ok(json!({"threads":threads,"projects":projects,"messages":messages}))
}

/// `history.list {q?, limit?, before?}` → `{live, threads, next, count}`: Conversation history, the old Scratch chats (the sidebar's group, `sidebar::scratch_chats`).
/// `live` are the chats that want attention (an ask, a running turn, still on the Pinned or Active shelf): always shown. `threads` the rest, newest first, paged
/// like `threads.list`. `q` keeps the chats whose title has every word of it, as the sidebar's search does. `count` is every chat, the search aside.
async fn history(hub: &Arc<Hub>, p: &Value) -> Result<Value, Value> {
    let (q, lim) = (s(p, "q").trim().to_string(), limit_of(p, 50, 200));
    let now = now_ms() / 1000;
    let pol_all: Option<Vec<(String, bool)>> = crate::statehost::policies().and_then(|x| x.with_state(|st| crate::sidebar::scratch_chats(st, now, "").into_iter().map(|(i, _, l)| (i.to_string(), l)).collect::<Vec<_>>()));
    let (count, matched, snaps) = {
        let g = hub.model().await;
        let all: Vec<(String, bool)> = pol_all
            // without the policy state (a hub that has not started it): the model's chats, none of them live
            .unwrap_or_else(|| g.threads.iter().filter(|(_, t)| t.project == crate::sidebar::SCRATCH && !t.deleted && !t.archived).map(|(i, _)| (i.clone(), false)).collect());
        let all: Vec<(String, bool)> = all.into_iter().filter(|(i, _)| g.threads.get(i).map_or(false, |t| !t.deleted)).collect();
        let count = all.len();
        let matched: Vec<(String, bool)> = all.into_iter().filter(|(i, _)| q.is_empty() || g.threads.get(i).map_or(false, |t| crate::sidebar::word_hit(&t.title, &q))).collect();
        let snaps = ThreadSnap::capture_many(hub.store.path(), &g, matched.iter().map(|(i, _)| i.as_str()));
        (count, matched, snaps)
    };
    let asks = open_ask_counts(hub);
    let live: Vec<Value> = matched.iter().filter(|(_, l)| *l).filter_map(|(i, _)| snaps.get(i).map(|s| thread_json_from_snap(hub, i, s, &asks))).collect();
    let rest: Vec<(u64, String, Value)> = matched.iter().filter(|(_, l)| !*l).filter_map(|(i, _)| snaps.get(i).map(|s| { let v = thread_json_from_snap(hub, i, s, &asks); (v["updatedAt"].as_u64().unwrap_or(0), i.clone(), v) })).collect();
    let (threads, next) = page_of(rest, lim, s(p, "before"));
    Ok(json!({"live":live,"threads":threads,"next":next,"count":count}))
}

/// `chats.list {q?, settled?, limit?=50, before?}` → `{threads, next, count}`: project-free quick chats (`project == "chats"`).
async fn chats(hub: &Arc<Hub>, p: &Value) -> Result<Value, Value> {
    let (q, lim) = (s(p, "q").trim().to_string(), limit_of(p, 50, 200));
    let want = p.get("settled").and_then(Value::as_bool);
    let raw: Vec<(String, String)> = {
        let g = hub.model().await;
        g.threads.iter()
            .filter(|(i, t)| crate::sidebar::is_chats(&t.project) && !t.deleted && !t.archived && !crate::state::is_mail_run_id(i))
            .map(|(i, t)| (i.clone(), t.title.clone()))
            .collect()
    };
    let visible: Vec<(String, String)> = raw.into_iter().filter(|(i, _)| !run_hidden(i)).collect();
    let count = visible.len();
    let matched: Vec<String> = visible.into_iter()
        .filter(|(i, title)| (q.is_empty() || crate::sidebar::word_hit(title, &q)) && want.map_or(true, |w| flags_of(i).1 == w))
        .map(|(i, _)| i)
        .collect();
    let snaps = { let g = hub.model().await; ThreadSnap::capture_many(hub.store.path(), &g, matched.iter().map(String::as_str)) };
    let asks = open_ask_counts(hub);
    let rows: Vec<(u64, String, Value)> = matched.iter()
        .filter_map(|i| snaps.get(i).map(|s| { let v = thread_json_from_snap(hub, i, s, &asks); (v["updatedAt"].as_u64().unwrap_or(0), i.clone(), v) }))
        .collect();
    let (threads, next) = page_of(rows, lim, s(p, "before"));
    Ok(json!({"threads":threads,"next":next,"count":count}))
}

pub(super) async fn mentions(hub: &Arc<Hub>, p: &Value) -> Result<Value, Value> {
    let q = s(p, "q").trim().to_lowercase(); let kind = s(p, "kind"); let lim = limit_of(p, 12, 50);
    use crate::session::composer::mention as mn;
    let before = s(p, "before");
    if matches!(kind, "%" | ">") && before.contains('~') {
        if let Some(items) = mn::scoped_choices(&mn::machines_arc(), before, kind.chars().next().unwrap(), &q, lim) {
            return Ok(json!({"items":items}))
        }
    }
    let want = |k: &str| kind.is_empty() || kind == k;
    let mut items: Vec<Value> = vec![];
    // `word` is what the desktop's popup puts in the draft (session/mention.rs): a name's slug, which `/give` and the reference cards read; a thread whose slug is not unique gets its id after it
    use crate::session::composer::mention::slug;
    let mut push = |sigil: &str, id: &str, label: &str, detail: &str, word: String| {
        if q.is_empty() || contains(label, &q) || contains(&word, &q) || contains(&slug(label), &q) {
            items.push(json!({"sigil":sigil,"id":id,"label":label,"detail":detail,"word":word}))
        }
    };
    let mut pebble_out: Vec<Value> = Vec::new();
    let used_pebble_dir = if want("@") || want("#") || want(">") || want("%") {
        let th_here = s(p, "thread");
        crate::statehost::policies().and_then(|pol| pol.with_state(|st| {
            let mut out: Vec<Value> = Vec::new();
            let here_project = st.threads.get(th_here).map(|t| t.project.as_str()).unwrap_or("");
            if want("@") {
                let uber = st.settings.get("uber.bot").map(String::as_str).unwrap_or("");
                let mut bs: Vec<_> = st.pebble.bots_iter()
                    .filter(|b| !b.slug.is_empty())
                    .filter_map(|b| {
                        let sc = crate::state::pebble::sigil_score(&b.slug, &b.name_lower, &q);
                        (sc > 0).then_some((sc, b))
                    }).collect();
                bs.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.talked.max(b.1.created).cmp(&a.1.talked.max(a.1.created))).then(a.1.slug.cmp(&b.1.slug)));
                for (_, b) in bs.into_iter().take(lim) {
                    let plain = if !uber.is_empty() && b.id == uber { "uberbot" } else { "bot" };
                    let detail = st.pebble.summary(&b.thread).map(str::to_string).unwrap_or_else(|| plain.to_string());
                    out.push(json!({"sigil":"@","id":b.id,"label":b.name,"detail":detail,"word":format!("@{}", b.slug)}));
                }
            }
            if want("#") {
                let mut rs: Vec<_> = st.pebble.rooms_iter()
                    .filter(|r| !r.slug.is_empty())
                    .filter_map(|r| {
                        let sc = crate::state::pebble::sigil_score(&r.slug, &r.name_lower, &q);
                        (sc > 0).then_some((sc, r))
                    }).collect();
                rs.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.members.cmp(&a.1.members)).then(a.1.slug.cmp(&b.1.slug)));
                for (_, r) in rs.into_iter().take(lim) {
                    let detail = if r.members == 1 { "1 member".to_string() } else { format!("{} members", r.members) };
                    out.push(json!({"sigil":"#","id":r.id,"label":r.name,"detail":detail,"word":format!("#{}", r.slug)}));
                }
            }
            if want(">") {
                for h in st.pebble.query_thread_sigil(&q, th_here, here_project, false, lim) {
                    let w = if h.duplicate_slug { format!("{}-{}", h.slot.slug, h.slot.id.rsplit('-').next().unwrap_or("")) } else { h.slot.slug.clone() };
                    let detail = st.pebble.summary(&h.slot.id).map(str::to_string).unwrap_or_else(|| {
                        if crate::sidebar::is_chats(&h.slot.project) { crate::sidebar::CHATS_TITLE.to_string() }
                        else { st.projects.get(&h.slot.project).map_or(String::new(), |x| x.title.clone()) }
                    });
                    out.push(json!({"sigil":">","id":h.slot.id,"label":h.slot.title,"detail":detail,"word":format!(">{w}")}));
                }
            }
            if want("%") {
                let mut pr: Vec<_> = st.pebble.projects_iter()
                    .filter(|x| x.id != crate::sidebar::SCRATCH && !crate::sidebar::is_chats(&x.id))
                    .filter_map(|x| {
                        let sc = crate::state::pebble::sigil_score(&x.slug, &x.title_lower, &q);
                        (sc > 0 && !x.slug.is_empty()).then_some((sc, x))
                    }).collect();
                pr.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.created.cmp(&a.1.created)).then(a.1.title_lower.cmp(&b.1.title_lower)).then(a.1.id.cmp(&b.1.id)));
                for (_, x) in pr.into_iter().take(lim) {
                    let detail = st.pebble.summary(&x.id).map(str::to_string).unwrap_or_else(|| x.root.clone());
                    out.push(json!({"sigil":"%","id":x.id,"label":x.title,"detail":detail,"word":format!("%{}", x.slug)}));
                }
            }
            out
        }))
    } else { None };
    let used_pebble = used_pebble_dir.is_some();
    if let Some(pebble_items) = used_pebble_dir {
        pebble_out = pebble_items;
    } else {
        if want("@") { let d = crate::bots::api::directory(hub).await; for b in d["bots"].as_array().into_iter().flatten() { push("@", s(b, "id"), s(b, "name"), if b["uber"] == true { "uberbot" } else { "bot" }, format!("@{}", slug(s(b, "name")))) } }
        if want("#") { let d = crate::bots::api::directory(hub).await; for r in d["rooms"].as_array().into_iter().flatten() { push("#", s(r, "id"), s(r, "name"), "room", format!("#{}", slug(s(r, "name")))) } }
        if want(">") || want("%") {
            let g = hub.model().await;
            if want(">") {
                let mut seen: HashMap<String, usize> = HashMap::new(); for (_i, t) in g.threads.iter().filter(|(i, t)| !t.deleted && !run_hidden(i)) { *seen.entry(slug(&t.title)).or_default() += 1 }
                let mut ts: Vec<_> = g.threads.iter().filter(|(i, t)| !t.deleted && !run_hidden(i) && !t.archived && !slug(&t.title).is_empty()).collect(); ts.sort_by(|a, b| b.1.activity.cmp(&a.1.activity));
                for (i, t) in ts.into_iter().take(200) { let w = slug(&t.title); let w = if seen.get(&w).copied().unwrap_or(0) > 1 { format!("{w}-{}", i.rsplit('-').next().unwrap_or("")) } else { w };
                    push(">", i, &t.title, if crate::sidebar::is_chats(&t.project) { crate::sidebar::CHATS_TITLE } else { g.projects.get(&t.project).map_or("", |x| x.title.as_str()) }, format!(">{w}")) }
            }
            if want("%") { for (i, x) in g.projects.iter().filter(|(i, x)| !x.removed && i.as_str() != crate::sidebar::SCRATCH && !crate::sidebar::is_chats(i)) { push("%", i, &x.title, &x.root, format!("%{}", slug(&x.title))) } }
        }
    }
    drop(push);
    if want("&") {
        let far_link = far_link_of(p);
        let all = if !far_link.is_empty() {
            Arc::new(crate::settings::models::all_value_of(&models_info_for(hub, &far_link)))
        } else {
            crate::settings::models::all_value()
        };
        for (prov, rows) in all.as_object().into_iter().flatten() {
            for r in rows.as_array().into_iter().flatten() {
                if r["ok"] != true { continue }
                let id = format!("{prov}/{}", s(r, "value"));
                let detail = s(r, "label");
                if mn::matches_model_mention(&id, detail, &q) {
                    items.push(json!({"sigil":"&","id":id,"label":id,"detail":detail,"word":format!("&{id}")}));
                }
            }
        }
    }
    if want("~") { items.extend(mn::machine_choices(&mn::machines_arc(), &q, lim)); }
    items.extend(pebble_out);
    if want("$") {
        let th = s(p, "thread");
        let scope = match super::skill_scope_of(th) {
            Some(scope) => scope,
            None => {
                let (project, root, worktree, provider, model) = {
                    let state = hub.model().await;
                    state.threads.get(th).map(|t| (t.project.clone(),
                        state.projects.get(&t.project).map(|p| p.root.clone()).unwrap_or_default(),
                        t.worktree.clone(), t.provider.clone(), t.model.clone()))
                        .unwrap_or_else(|| (String::new(), String::new(), String::new(), "claude".into(), String::new()))
                };
                let cwd = if !worktree.is_empty() && hub.setting(&format!("kicad.main.{th}")).await.as_deref() != Some("on") { worktree } else { root };
                let bound = hub.setting(&format!("account.thread.{th}.{provider}")).await.is_some_and(|r|
                    serde_json::from_str::<Value>(&r).ok().is_none_or(|j| !s(&j, "id").is_empty()));
                let directory = crate::bots::api::directory(hub).await;
                let bot = directory["bots"].as_array().into_iter().flatten()
                    .find(|b| !th.is_empty() && b["thread"] == th).map(|b| s(b, "id").to_owned()).unwrap_or_default();
                Arc::new(crate::session::composer::mention::skill_scope_of((cwd, provider, project, bot, bound, model)))
            }
        };
        for row in crate::agents::skills::rows(&scope.skills, &format!("${q}"), &scope.provider, scope.isolated) {
            let word = s(&row, "word").to_string();
            if word.starts_with('$') && !word.starts_with("$install") && !word.starts_with("$replace") {
                items.push(json!({"sigil":"$","id":word,"label":s(&row,"label"),"detail":s(&row,"desc"),"word":word}));
            }
        }
    }
    items.truncate(lim);
    // what the desktop's popup says of a thread, project or bot (0.14's menu): the summary the writing model made of it, when there is one
    // (the PebbleIndex fast path already populated summaries in-memory for @, >, % above).
    if !used_pebble {
        let dir = if items.iter().any(|i| i["sigil"] == "@") { crate::bots::api::directory(hub).await } else { Value::Null };
        for it in items.iter_mut() {
            let id = if it["sigil"] == "@" { dir["bots"].as_array().into_iter().flatten().find(|b| b["id"] == it["id"]).and_then(|b| b["thread"].as_str()).unwrap_or("").to_string() } else if matches!(it["sigil"].as_str(), Some(">" | "%")) { s(it, "id").to_string() } else { continue };
            if let Some(sum) = hub.setting(&format!("summary.{id}")).await.filter(|x| !x.trim().is_empty()) { it["detail"] = json!(sum); }
        }
    }
    Ok(json!({"items":items}))
}

/// What a `lists` subscription hears when notifications were dealt with: their keys and the badge now. `all`: Mark all as read, so everything this hub
/// put on the device goes, the keys it no longer knows too.
pub fn clear_of(e: &Value) -> Value {
    let mut out = json!({"keys":e["keys"],"badge":e["badge"]});
    if e["all"] == true { out["all"] = json!(true); }
    out
}
/// Notifications for a `lists` subscription: an ask opened, a turn that ended (done or failed).
pub fn notify_of(e: &Value) -> Value {
    let thread = e["thread"].as_str().unwrap_or("");
    let ask = e["ask"].as_str().unwrap_or("");
    let sub = e["sub"].as_str().unwrap_or("");
    let room = e["room"].as_str().unwrap_or("");
    let link = e["link"].as_str().unwrap_or("");
    let url = e["url"].as_str().filter(|s| !s.is_empty()).map(str::to_string)
        .unwrap_or_else(|| crate::settings::alerts::deep_link(thread, ask, sub, room, link));
    let mut out = json!({"kind":e["kind"],"thread":e["thread"],"ask":e["ask"],"key":e["key"],"title":e["title"],"body":e["body"],"badge":e["badge"],"through":e["through"],"sound":e["sound"].as_bool().unwrap_or(true),"link":link,"url":url});
    if let Some(text)=e["quick"].as_str().filter(|t|!t.is_empty()) {out["quick"]=json!(text);}
    // data/1 reserves sub for the numeric lists subscription (d in data/mod.rs).
    if !sub.is_empty() { out["subKey"] = json!(sub); }
    if !room.is_empty() { out["room"] = json!(room); }
    let hub = crate::push::hub_url();
    if !hub.is_empty() { out["hub"] = json!(hub); }
    out
}


/// `project.card`'s answer from a `fab.look` card: the goal, and the boards by name (the project's own first, as the card lists them).
pub fn project_card(card: &Value) -> Value {
    let boards: Vec<String> = card["board_files"].as_array().into_iter().flatten().filter_map(Value::as_str)
        .map(|f| f.rsplit('/').next().unwrap_or(f).trim_end_matches(".kicad_pcb").to_string()).filter(|n| !n.is_empty()).collect();
    let mut out = json!({"goal": card["goal"].as_str().unwrap_or(""), "boards": boards});
    let lead = card["lead_days"].as_u64().unwrap_or(0);
    if lead > 0 { out["lead_days"] = json!(lead); }
    if let Some(w) = card["estimate_warnings"].as_str().filter(|w| !w.is_empty()) { out["estimate_warnings"] = json!(w); }
    out
}
/// The project's home page (feature "projecthome"), from the hub's own snapshot (`commands/home.rs`) and project card (`settings/fab.rs` `look_project`):
/// the goal and notes as written, the parts to order (name, kind, fab file), the boards (the snapshot's, then the card's board files, paths from the
/// project's root, 12 at most), the mechanical models (biggest first: the assembly), and what the last estimate said beyond a price: `leadDays`
/// (0: none) and `warnings`, each once.
pub fn project_home(project: &str, snap: &Value, card: &Value) -> Value {
    let root = snap["root"].as_str().unwrap_or("");
    let rel = |p: &str| p.strip_prefix(root).filter(|_| !root.is_empty()).map(|r| r.trim_start_matches('/').to_string()).unwrap_or_else(|| p.to_string());
    let arts = |kind: &'static str| snap["artifacts"].as_array().into_iter().flatten().filter(move |a| a["kind"] == kind);
    let ci = card["intent"].as_str().unwrap_or("");
    let intent = if ci.trim().is_empty() && arts("intent").next().is_some() { snap["intent"].as_str().unwrap_or("") } else { ci };
    let mut boards: Vec<String> = arts("board").map(|a| rel(a["path"].as_str().unwrap_or(""))).filter(|p| !p.is_empty()).collect();
    for b in card["board_files"].as_array().into_iter().flatten().filter_map(Value::as_str) { if !boards.iter().any(|o| o == b) { boards.push(b.to_string()); } }
    boards.truncate(12);
    let mut mech: Vec<(String, String, u64)> = arts("mech").map(|a| { let p = rel(a["path"].as_str().unwrap_or("")); let n = p.rsplit('/').next().unwrap_or("").to_string(); (p, n, a["size"].as_u64().unwrap_or(0)) }).collect();
    mech.sort_by(|a, b| b.2.cmp(&a.2).then(a.1.cmp(&b.1)));
    let parts: Vec<Value> = card["parts"].as_array().into_iter().flatten().map(|x| json!({"name": x["name"].as_str().unwrap_or(""), "kind": x["kind"].as_str().unwrap_or(""), "path": x["path"].as_str().unwrap_or("")})).collect();
    let warnings: Vec<&str> = card["estimate_warnings"].as_str().unwrap_or("").split("; ").map(str::trim).filter(|w| !w.is_empty()).collect();
    json!({"project": project, "root": root, "intent": intent, "parts": parts, "boards": boards,
        "mech": mech.iter().map(|(p, n, z)| json!({"path": p, "name": n, "size": z})).collect::<Vec<_>>(),
        "leadDays": card["lead_days"].as_u64().unwrap_or(0), "warnings": warnings})
}
// ---- viewers, files, browser (each the hub's own request, for the folder of the thread) ----
pub(super) async fn root_of(hub: &Arc<Hub>, thread: &str) -> Result<String, Value> {
    // a thread of a linked machine: the folder over there (its mirror holds the project's root and the thread's worktree)
    if let Some((_, root)) = machines::far_root(hub, thread) { return Ok(root) }
    crate::files::root_of(hub, thread).await.map(|p| p.to_string_lossy().into_owned()).ok_or_else(|| err("that thread has no folder"))
}
/// The folder a thread's design is shown from, once it has answered (files/reach.rs): a silent one is an error in words, and no worker waits for it.
pub(crate) async fn design_of(hub: &Arc<Hub>, thread: &str) -> Result<String, Value> {
    crate::files::reach::design_root(&root_of(hub, thread).await?).await.map_err(|s| json!({"message": s.to_string(), "errorCode": crate::files::reach::CODE}))
}
/// A reply's `result`, or its error.
// File contents and diffs can be large. Transfer the owned payload out of its envelope.
fn result(mut r: Value) -> Value { r.get_mut("result").map(Value::take).unwrap_or_else(|| json!({})) }
fn entries_of(text: &str, dir: &str) -> Vec<Value> {
    // the hub's listing: one line per entry, `d` or `f`, a tab, the size, a tab, the name
    text.lines().filter_map(|l| { let mut it = l.splitn(3, '\t'); let (k, size, name) = (it.next()?, it.next()?, it.next()?);
        let mut e = json!({"dir":k.starts_with('d'),"size":size.parse::<u64>().unwrap_or(0),"name":name});
        // listed, but not to be opened: the word why
        let why = crate::files::dir::unopenable(&crate::files::fm::join(dir, name)); if !why.is_empty() { e["why"] = json!(why) }
        Some(e) }).collect()
}
async fn viewer_files(hub: &Hub, thread: &str, root: &str) -> Value {
    use crate::files::kicad::{boards, gerber, histsteps, project, system};
    let r = root.to_string();
    let (f, default, list, eb, gerbers, systems) = crate::files::reach::blocking(move || {
        let f = project::read(&r);
        let default = boards::default_board(&r, &f.pcb);
        let at = std::path::Path::new(&r);
        let (all, sys) = boards::find_with_systems(at);
        let list = boards::pick(&all, &default);
        (f, default, list, project::backends(&r), gerber::has_gerbers(at), system::wire(at, &system::systems(at, &sys)))
    }).await;
    let default = default.as_str();
    let active = histsteps::active_board(hub, thread, root, &list).await;
    json!({"systems":systems,"root":root,"pro":f.pro,"pcb":f.pcb,"sch":f.sch,"cad":eb.active,"edaBackends":eb.available,
        "sexcrandr":true,"boards":machines::board_rows(root, &list, default),"activeBoard":active,"hasGerbers":gerbers})
}

/// Only the rail's availability bit. Opening a system still checks its files immediately.
/// Share an unfinished walk too. The map lock is never held while walking or waiting for another caller.
fn rail_system(root: &str, now: std::time::Instant, look: impl FnOnce() -> bool) -> bool {
    use std::sync::{LazyLock, OnceLock};
    type Answer = Arc<OnceLock<(std::time::Instant, bool)>>;
    static ROOTS: LazyLock<Mutex<HashMap<String, (std::time::Instant, Answer)>>> = LazyLock::new(Default::default);
    let answer = {
        let mut roots = ROOTS.lock().unwrap_or_else(|e| e.into_inner());
        if roots.len() >= 256 && !roots.contains_key(root) {
            // If all slots are in use, do this request as before rather than evicting a walk in progress.
            let oldest = roots.iter().filter(|(_, (_, v))| Arc::strong_count(v) == 1)
                .min_by_key(|(_, (_, v))| v.get().map(|(at, _)| *at)).map(|(k, _)| k.clone());
            let Some(old) = oldest else { drop(roots); return look() };
            roots.remove(&old);
        }
        let entry = roots.entry(root.to_string()).or_insert_with(|| (now, Answer::default()));
        let expired = match entry.1.get() {
            Some((at, _)) => now.saturating_duration_since(*at) >= Duration::from_secs(1),
            // A dead mount can strand the first walk even after the path has recovered.
            None => now.saturating_duration_since(entry.0) > Duration::from_secs(2),
        };
        if expired { *entry = (now, Answer::default()); }
        entry.1.clone()
    };
    answer.get_or_init(|| { let present = look(); (std::time::Instant::now(), present) }).1
}

async fn viewers(hub: &Arc<Hub>, c: &mut Conn, m: &str, p: &Value, is_browser: bool) -> Option<Result<Value, Value>> {
    let th = s(p, "thread");
    Some(async {
        match m {
            // the docking layout for this device (data/layout.rs, feature `layout`)
            "viewer.layout" | "viewer.layout.act" => super::layout::call(hub, c, m, p).await,
            "viewer.files" if machines::is_far(th) => { let (_, root) = machines::far_root(hub, th).ok_or_else(|| err("that thread has no folder"))?;
                let r = result(rpc(hub, c, "boards.list", json!({"thread":th,"activeBoard":true})).await?);
                let mut v = machines::board_files(&root, s(&r, "board_default"));
                let list: Vec<String> = r["board_list"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
                v["boards"] = machines::board_rows(&root, &list, s(&r, "board_default"));
                v["activeBoard"] = json!(s(&r, "activeBoard"));
                v["systems"] = if r["systems"].is_array() { r["systems"].clone() } else { json!([]) }; // a hub from before them sends none
                v["hasGerbers"] = json!(false); Ok(v) }
            "viewer.refs" | "viewer.compare" if machines::is_far(th) => Err(err("That is shown on its own machine only for now.")),
            "mech.list" if machines::is_far(th) => {
                let (_, root) = machines::far_root(hub, th).ok_or_else(|| err("that thread has no folder"))?;
                let r = rpc(hub, c, "files.dir", json!({"thread": th, "path": "mech", "dir": "mech"})).await?;
                let res = result(r);
                let mut parts = Vec::new();
                let mut renders = Vec::new();
                for e in entries_of(machines::listing_of(&res), "mech") {
                    if e["dir"] == true || e["why"].is_string() { continue }
                    let name = s(&e, "name");
                    if name.is_empty() { continue }
                    let full = format!("{}/mech/{name}", root.trim_end_matches('/'));
                    if crate::files::fm::is_cad(&name) { parts.push(full); }
                    else if matches!(name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp") { renders.push(full); }
                }
                let primary = parts.first().cloned().unwrap_or_default();
                Ok(json!({"parts": parts, "renders": renders, "primary": primary}))
            }
            // `boards`: the project's boards for the viewer's picker (two or more; the desktop's Boards menu, `boards.list`), each with the files its pages watch
            // the design's folder: the main checkout for a hardware project's thread with a code worktree (which holds no board), as boards.list reads it
            "viewer.files" => {
                let root = design_of(hub, th).await?;
                Ok(viewer_files(hub, th, &root).await)
            }
            "viewer.eda" => {
                if machines::is_far(th) { return Err(err("switching EDA backend on another machine is not supported yet")) }
                let backend = s(p, "backend");
                if !matches!(backend, "" | "auto" | "kicad" | "tscircuit") { return Err(err("Choose auto, kicad or tscircuit")) }
                let root = design_of(hub, th).await?;
                let key = format!("{}{root}", crate::files::kicad::project::PROJECT_SETTING_PREFIX);
                rpc(hub, c, "setting.set", json!({"key": key, "value": backend})).await?;
                Ok(viewer_files(hub, th, &root).await)
            }
            "viewer.watch" if s(p, "kind") == "layout" => super::layout::watch(hub, c, p).await,
            "viewer.watch" => {
                // a watch of one source lets this connection's layout set go (the hub's `kicad.watch.set` is released by `leave`): the connection stops holding it only
                // once the hub's handler has answered this watch, so an invalid request changes nothing
                let leaving = super::layout::global(&hub.cfg.home).held(c.client).is_some();
                // the design's folder, as viewer.files answers it: a hardware thread working in a code worktree has no board there
                let raw_kind = s(p, "kind"); let raw_path = s(p, "path");
                if raw_kind == "gerbers" && machines::is_far(th) { return Err(err("Gerbers of a project on another machine are not shown yet")) }
                let root = design_of(hub, th).await?;
                if raw_path.split(['/', '\\']).any(|x| x == "..") || raw_path.contains('\0') { return Err(err("that path is not in this project")) }
                let (kind, path) = if raw_kind == "gerbers" {
                    if !raw_path.is_empty() { return Err(err("that path is not in this project")) }
                    let set = crate::files::kicad::gerber::default_set(std::path::Path::new(&root))
                        .ok_or_else(|| err("no Gerbers in this project"))?.to_string_lossy().into_owned();
                    ("board", set)
                } else {
                    let path = if raw_path.is_empty() || crate::plat::fs::is_abs(raw_path) { raw_path.to_string() } else { format!("{root}/{raw_path}") };
                    (raw_kind, path)
                };
                let mut q = machines::on_link(json!({"kind":kind,"root":root,"path":path}), th);
                if !s(p, "tree").is_empty() { q["tree"] = p["tree"].clone() }
                if !s(p, "kept").is_empty() { q["kept"] = p["kept"].clone() }
                if p.get("keptChunks").is_some_and(Value::is_array) { q["keptChunks"] = p["keptChunks"].clone() }
                if p["force"] == true { q["force"] = json!(true) }
                if p["places"] == true { q["places"] = json!(true) }
                if p["pack"] == true { q["pack"] = json!(true) }
                if p["levels"].is_u64() { q["levels"] = p["levels"].clone() }
                // (another machine's model comes whole: its frames pass through this hub, which keeps none of them)
                if p["patch"] == true && !machines::is_far(th) { q["patch"] = json!(true) }
                if leaving { q["leave"] = json!(true) }
                // Split of a board picked in the viewer (`viewer.files` → `boards`, a row's `pcb`): its file and the schematic beside it are the panes' sources
                let board = s(p, "board");
                if kind == "split" && !board.is_empty() {
                    let board = if crate::plat::fs::is_abs(board) { board.to_owned() } else { format!("{root}/{board}") };
                    if !crate::files::kicad::watch::board_under_root(&root, &board) { return Err(err("that board is not in this project")) }
                    q["board"] = json!(board);
                }
                q["fresh"] = json!(true); // a phone holds only what `kept` names after a switch: models and parts come again (kicad/watch.rs `forget`) // the model the phone has cached (plot::mesh_id, hex): not sent again
                let r = result(rpc(hub, c, "kicad.watch", q).await?);
                if leaving { super::layout::global(&hub.cfg.home).hold(c.client, None) }
                Ok(json!({"root":root,"keys":r.get("keys").cloned().unwrap_or(json!([]))})) // the plots this view shows: a phone drops what comes late for the one it left
            }
            "viewer.rail" => {
                use crate::present::rail::{rail, RailInput};
                let (page, diff) = (s(p, "page"), p["diff"] == true);
                // a room's page (`room: <id>`, no thread): the list the desktop's presenter makes for it (present/screen.rs), every entry
                // that needs a thread folded and saying why; the terminal is the room's own (`room:<id>`, term/mod.rs)
                let room = s(p, "room");
                if !room.is_empty() {
                    // a swarm's page keeps the rail of the thread its viewer shows (present/rail.rs `room`, the one rule): no list of its own
                    let swarm = match crate::bots::api::of(hub) { Some(b) => b.world_read().await.room(room).is_some_and(|r| r.swarm()), None => false };
                    let mut items = rail(RailInput { no_project: true, ..Default::default() });
                    let has = json!({"board": false, "schematic": false, "mech": false, "gerbers": false});
                    if !crate::present::rail::room(&mut items, swarm, &crate::present::rail::terminal(&hub.info_now(), &format!("room:{room}"))) {
                        return Ok(json!({"rail": null, "has": has, "mode": "swarm"}));
                    }
                    return Ok(json!({"rail": items, "has": has, "mode": "room"}));
                }
                // a project's page (`project: <id>`, no thread of its own): the list is the one of the project's thread that carries the page's
                // panes (`host`: `prefer` while it is a live thread of the project, else its most recent one), so every thread-keyed call
                // (the layout, the files, the browser, the terminal) takes `host` as it is and the badges are what those pages show. A project
                // with no thread yet answers from its own folder as `host: "project-home-<id>"` (the pages that only read take it: Files, Board,
                // Schematic, 3D, Mech, Review); `ensure: true` makes its first thread, once, and no turn, for the pages that need one.
                let project = s(p, "project");
                let mut host = String::new();
                if !project.is_empty() {
                    if machines::is_far(project) { return Err(err("That project is shown on its own machine only for now.")) }
                    static ENSURE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
                    let _one = if p["ensure"] == true { Some(ENSURE.lock().await) } else { None };
                    let known = { let m = hub.model().await;
                        host = crate::present::rail::host(m.threads.iter().filter(|(_, t)| t.project == project && !t.archived && !t.deleted).map(|(id, t)| (id.as_str(), t.activity)), s(p, "prefer"));
                        m.projects.get(project).is_some_and(|pr| !pr.removed) && !crate::sidebar::is_chats(project) };
                    if !known { return Err(err("that project is not here")) }
                    if host.is_empty() && p["ensure"] == true {
                        let r = rpc(hub, c, "thread.create", json!({"project": project, "env": "local"})).await?;
                        host = r["thread"].as_str().unwrap_or("").to_string();
                        if host.is_empty() { return Err(err("no thread was made")) }
                        // made to carry the page's panes: in no list until someone writes in it (present/sections.rs `page_host_quiet`)
                        rpc(hub, c, "setting.set", json!({"key": format!("sidebar.pagehost.{host}"), "value": "1"})).await?;
                    }
                    // no thread yet: the project's own folder by its standing name (files/threadpath.rs), which the pages that only read take
                    if host.is_empty() { host = format!("project-home-{project}"); }
                }
                let th = if project.is_empty() { th } else { host.as_str() };
                let (mut items, has) = if machines::is_far(th) {
                    machines::far_root(hub, th).ok_or_else(|| err("that thread has no folder"))?;
                    (
                        rail(RailInput { board: true, schematic: true, mech: true, gerbers: false, simulation: false, altium: false, page, diff, no_project: false, ..Default::default() }),
                        json!({"board": true, "schematic": true, "mech": true, "gerbers": false}),
                    )
                } else if hub.model().await.threads.get(th).is_some_and(|t| crate::sidebar::is_chats(&t.project)) {
                    (
                        rail(RailInput { board: false, schematic: false, mech: false, gerbers: false, simulation: false, altium: false, page, diff: false, no_project: true, ..Default::default() }),
                        json!({"board": false, "schematic": false, "mech": false, "gerbers": false}),
                    )
                } else if crate::files::reach::ask_for(&root_of(hub, th).await?, std::time::Duration::from_secs(1)).await.is_err() {
                    // its folder does not answer: every page is offered, as for a far thread, and says so itself; the thread opens without waiting for it
                    (
                        rail(RailInput { board: true, schematic: true, mech: true, page, diff, ..Default::default() }),
                        json!({"board": true, "schematic": true, "mech": true, "gerbers": false}),
                    )
                } else {
                    let root = design_of(hub, th).await?;
                    // (dozens of looks: on a thread that may wait, so a slow drive holds only this request)
                    // `system: true`: the app has the System page; one that does not say so gets no row it cannot open
                    let ask = p["system"] == true;
                    let (src, findings, system) = crate::files::reach::blocking(move || {
                        let at = std::path::Path::new(&root);
                        let system = ask && rail_system(&root, std::time::Instant::now(), || {
                            let f = crate::files::kicad::system::found(at);
                            !crate::files::kicad::system::systems(at, &f).is_empty()
                        });
                        let src = crate::present::viewer::rail_sources(&root);
                        let findings = if src.board || src.schematic { crate::files::kicad::checkrun::open_findings(&root) } else { (0, false) };
                        (src, findings, system)
                    }).await;
                    (
                        rail(RailInput { board: src.board, schematic: src.schematic, mech: src.mech, gerbers: src.gerbers, simulation: false, altium: src.altium, page, diff, no_project: false,
                            findings, system, ..Default::default() }),
                        json!({"board": src.board, "schematic": src.schematic, "mech": src.mech, "gerbers": src.gerbers, "system": system}),
                    )
                };
                // the same live signals the desktop's rail carries (present/thread.rs): the files the thread changed, a loaded browser page
                if !machines::is_far(th) {
                    let info = hub.info_now();
                    let (_, url) = crate::present::identity_context::browser(&info, th);
                    crate::present::rail::live(&mut items, crate::present::rail::diff_files(&info, th), !url.is_empty() && url != "about:blank", &crate::present::rail::terminal(&info, th));
                }
                // Goes away when viewer.layout exists on data/1: browser clients omit Split while phones keep it.
                if is_browser {
                    if let Some(arr) = items.as_array_mut() {
                        arr.retain(|it| it["id"].as_str() != Some("split"));
                    }
                }
                if !project.is_empty() { return Ok(json!({"rail": items, "has": has, "mode": "project", "host": host})) }
                Ok(json!({"rail": items, "has": has, "mode": "viewer"}))
            }
            "viewer.follow" => {
                let action = s(p, "action");
                if !action.is_empty() && !crate::files::kicad::follow::act(th, action) { return Err(err("action: on, off, pause or resume")) }
                Ok(crate::files::kicad::follow::picture(th))
            }
            // the Layers menu and Compare (feature "layers"): the hub's own focus rules and comparison paths, so the phones decide nothing
            "viewer.layers" => {
                let n = |k: &str| p[k].as_u64().unwrap_or(0) as u32;
                crate::present::viewer::layer_reply(s(p, "kind"), n("present"), n("off"), s(p, "focus"), s(p, "action"), s(p, "value")).ok_or_else(|| err("no such layer action"))
            }
            "viewer.refs" => {
                let r = result(rpc(hub, c, "history.refs", json!({"thread":th})).await?);
                Ok(json!({"refs":crate::present::viewer::ref_rows(s(&r, "refs")).into_iter().map(|(kind, label, commit)| json!({"kind":kind,"label":label,"commit":commit})).collect::<Vec<_>>()}))
            }
            "viewer.compare" => {
                let root = design_of(hub, th).await?; let (kind, commit, file) = (s(p, "kind"), s(p, "commit"), s(p, "path"));
                if !matches!(kind, "board" | "schematic") { return Err(err("only a board or a schematic compares")) }
                if file.split('/').any(|x| x == "..") || file.contains(['\0', '\n', '\t']) { return Err(err("that path is not in this project")) }
                let r = result(rpc(hub, c, "history.refs", json!({"thread":th})).await?);
                if !crate::present::viewer::ref_rows(s(&r, "refs")).iter().any(|x| x.2 == commit) { return Err(err("that version is not in this project")) }
                let file = if file.is_empty() { s(&r, if kind == "board" { "pcb" } else { "sch" }).to_string() } else if crate::plat::fs::is_abs(file) { file.to_string() } else { format!("{root}/{file}") };
                let bits = p["bits"].as_u64().unwrap_or(0) as u32;
                let Some(path) = crate::present::viewer::compare_path(s(&r, "git"), s(&r, "top"), commit, &file, bits) else { return Err(err("that file is not in this repository")) };
                rpc(hub, c, "kicad.watch", json!({"kind":kind,"root":root,"path":path})).await?; Ok(json!({"root":root}))
            }
            "viewer.probe" => rpc(hub, c, "kicad.probe", json!({"key":s(p, "key"),"name":s(p, "name"),"value":s(p, "value")})).await.map(result),
            "viewer.redline" => rpc(hub, c, "kicad.redline", p.clone()).await.map(result),
            "viewer.optimize" => rpc(hub, c, "kicad.optimize", json!({"key":s(p, "key"),"kind":s(p, "kind"),"net":s(p, "net"),"layer":s(p, "layer"),"at":p["at"],"scope":s(p, "scope"),"thread":th})).await.map(result),
            "viewer.resync" => rpc(hub, c, "kicad.resync", json!({"key":s(p, "key")})).await.map(result),
            "viewer.box_select" => rpc(hub, c, "kicad.box_select", p.clone()).await.map(result),
            "viewer.mech_select" => rpc(hub, c, "kicad.mech_select", p.clone()).await.map(result),
            "viewer.refine" => rpc(hub, c, "kicad.refine", json!({"key":s(p, "key"),"at":p["at"],"r":p["r"]})).await.map(result),
            "viewer.info" => rpc(hub, c, "kicad.info", json!({"key":s(p, "key"),"at":p["at"],"idx":p["idx"]})).await.map(result),
            "files.entries" => {
                let r = rpc(hub, c, "files.dir", json!({"thread":th,"path":s(p, "path"),"dir":s(p, "path")})).await?; let res = result(r);
                Ok(json!({"dir":s(p, "path"),"entries":entries_of(machines::listing_of(&res), s(p, "path"))}))
            }
            "mech.list" => {
                // the hub's listing is `cksum` lines (`<crc> <size> <path>`): CAD models and pictures, as paths
                let res = result(rpc(hub, c, "mech.list", json!({"thread":th,"path":s(p, "path")})).await?);
                let paths: Vec<String> = s(&res, "mech").lines().filter_map(|l| l.splitn(3, ' ').nth(2).map(str::to_string)).collect();
                Ok(json!({"parts":paths.iter().filter(|p| crate::files::fm::is_cad(p)).collect::<Vec<_>>(),"renders":paths.iter().filter(|p| !crate::files::fm::is_cad(p)).collect::<Vec<_>>(),"primary":s(&res, "primary"),"catalog":res["catalog"].clone()}))
            }
            _ => { // browser
                if !known_any(hub, &*hub.model().await, th) { return Err(err("unknown thread")) }
                let owner = if is_browser { th.to_owned() } else { crate::term::driver::browser_owner(hub, th) };
                for q in browser_requests(&owner, p).map_err(|e| err(&e))? { rpc(hub, c, "bots.browser", q).await?; }
                Ok(json!({}))
            }
        }
    }.await)
}
/// A tab operation chooses exactly one action. The helper supplies the new
/// page from the hub setting, never from the client.
pub(super) fn tab_action(p: &Value) -> Option<Value> {
    match (p.get("new"), p.get("selectId"), p.get("closeId")) {
        (Some(Value::Bool(true)), None, None) => Some(json!({"new":true})),
        (None, Some(Value::String(id)), None) if !id.is_empty() => Some(json!({"selectId":id})),
        (None, None, Some(Value::String(id))) if !id.is_empty() => Some(json!({"closeId":id})),
        _ => None,
    }
}

/// The bots.browser requests for a phone's `browser {thread, op, ...}`. The toolbar's back, forward and reload take the page over and go
/// on its input queue like a tap or a key (the desktop's toolbar answers later on its own socket, which a data/1 reply cannot wait for).
pub(crate) fn browser_requests(th: &str, p: &Value) -> Result<Vec<Value>, String> {
    let mut q = p.clone(); if let Some(o) = q.as_object_mut() { o.remove("thread"); o.insert("bot".into(), json!(th)); }
    if s(p, "op") != "toolbar" { return Ok(vec![q]) }
    let cmd = s(p, "command");
    let mut input = match cmd {
        "back" | "forward" | "reload" => json!({}),
        "tabs" => tab_action(p).ok_or("invalid tab action")?,
        _ => return Err("unsupported browser toolbar command".into()),
    };
    input["bot"] = json!(th);
    input["op"] = json!(cmd);
    Ok(vec![json!({"bot":th,"op":"takeover"}), input])
}
/// Frames the hub pushes to this connection that a phone's viewer reads: a plot (binary CBOR, its "none" too: `plot_none`) and a browser frame's announcement.
pub fn wants_raw(b: &[u8]) -> bool { b.len() > 7 && (0xA0..=0xB7).contains(&b[0]) && b[1] == 1 && b[2..7] == [0x64, b'p', b'l', b'o', b't'] }
/// A JSON plot frame (why a view has nothing to draw) for this connection. The two codes the desktop has words for go as the catalog's English, which the
/// clients translate. A phone app tells a plot by the head `wants_raw` names and threw one with text keys alone away, so a file that was not there loaded
/// forever (issue #3948); iOS's decoder also stops at a boolean, so its flags go as 0 and 1. A browser reads the plain form.
pub fn plot_none(v: &Value, browser: bool) -> Vec<u8> {
    let (mut v, mut b) = (v.clone(), Vec::new());
    let words = match v["none"].as_str().map(|w| (w, w.strip_prefix("@bp.file-missing:"))) {
        Some((_, Some(name))) => Some(format!("The file is no longer in the folder: {name}")),
        Some(("@bp.file-unread", _)) => Some("This version of the file cannot be read.".to_string()),
        _ => None,
    };
    if let Some(w) = words { v["none"] = json!(w) }
    let rest: Vec<_> = v.as_object().into_iter().flatten().filter(|(k, _)| *k != "t").collect();
    // (a machine gone offline is told as a `plot` too, with no `none`: the apps would take that for an empty picture)
    if browser || !v["none"].is_string() || rest.len() > 22 { super::cbor_plain(&v, &mut b); return b }
    b.extend([0xA0 | (rest.len() as u8 + 1), 1]);
    super::cbor_plain(&v["t"], &mut b);
    for (k, x) in rest {
        super::cbor_plain(&json!(k), &mut b);
        super::cbor_plain(&x.as_bool().map_or_else(|| x.clone(), |y| json!(y as u8)), &mut b);
    }
    b
}
pub fn wants_value(v: &Value, sheets: bool) -> bool {
    if s(v, "t") == "sheets" { return sheets }
    matches!(s(v, "t"), "plot" | "shot" | "voice" | "star" | "migrating" | "hub.restarting" | "layout" | "link.open") || (s(v, "t") == "d" && matches!(s(v, "k"), "btw" | "kicad.review.focus" | "review"))
}

/// `composer.run {thread, text, attachments?}` (`attachments`: /spawn's pictures, positional.rs): the draft is one of `hello.commands`, run the way the desktop runs it (session/composer.rs). The answer's `kind` says what became of it: `btw` (a side
/// question, its answer comes as a push `{t:"d",k:"btw",thread,q,a}` to this socket only), `give`, `secret` (the app opens its masked box for `name`; `secret.set` saves), `intent`, or
/// `edit` (the composer takes `text`). A refusal is `error`, in plain words: the app keeps the draft and shows them.
async fn composer_run(hub: &Arc<Hub>, c: &mut Conn, p: &Value) -> Result<Value, Value> {
    use crate::session::composer::{btw_answer, intent_edit, word_of, Word, BTW_EMPTY};
    let (th, text) = (s(p, "thread"), s(p, "text"));
    if !known_any(hub, &*hub.model().await, th) { return Err(err("unknown thread")) }
    match word_of(text) {
        None => Err(err("not a command of the composer")),
        Some(Word::Btw(q)) if q.is_empty() => Err(err(BTW_EMPTY)),
        Some(Word::Btw(q)) => {
            if machines::is_far(th) {
                let r = rpc(hub, c, "thread.btw", json!({"thread": th, "q": q})).await?;
                let a = btw_answer(r["result"]["btw"].as_str().unwrap_or(""));
                let (h, client, thread, asked, ans) = (hub.clone(), c.client, th.to_string(), q.clone(), a.clone());
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    h.push(client, json!({"t":"d","k":"btw","thread":thread,"q":asked,"a":ans}));
                });
                return Ok(json!({"kind":"btw","q":q,"a":a}));
            }
            if let Some(why) = crate::settings::provider_notice::send_guard(hub).await {
                return Err(super::no_provider_err(why));
            }
            let (h, client, thread, asked) = (hub.clone(), c.client, th.to_string(), q.clone());
            tokio::spawn(async move { // the model may take a minute: this socket keeps answering meanwhile
                // Fresh non-attached client id so thread.btw keeps client > 0 checks without taking the attached desktop reply path.
                let who = crate::api::Caller { gen: String::new(), client: h.fresh_client() };
                let r = match h.rpc_for("thread.btw") { Some(x) => x.call(&h, &who, &json!(0), "thread.btw", &json!({"thread":thread,"q":asked})).await.into_iter().next().unwrap_or(Value::Null), None => Value::Null };
                let a = if r["ok"] == true {
                    btw_answer(r["result"]["btw"].as_str().unwrap_or(""))
                } else {
                    r["error"].as_str().filter(|e| !e.is_empty()).map(str::to_string).unwrap_or_else(|| btw_answer(""))
                };
                h.push(client, json!({"t":"d","k":"btw","thread":thread,"q":asked,"a":a}));
            });
            Ok(json!({"kind":"btw","q":q}))
        }
        Some(Word::Spawn) => super::positional::run(hub, c, p).await,
        Some(Word::Give) => rpc(hub, c, "bots.give", json!({"thread":th,"text":text.trim()})).await.map(|_| json!({"kind":"give"})),
        Some(Word::Secret(name)) => Ok(json!({"kind":"secret","name":name})),
        Some(Word::Settle) => rpc(hub, c, "thread.settle", json!({"thread":th})).await.map(|_| json!({"kind":"settle"})),
        Some(Word::Intent(b)) if b.is_empty() => { let card = crate::settings::fab::look(hub, th).await; Ok(json!({"kind":"edit","text":intent_edit(card["intent"].as_str().unwrap_or(""))})) }
        Some(Word::Intent(b)) => rpc(hub, c, "fab.intent", json!({"thread":th,"text":b})).await.map(|_| json!({"kind":"intent"})),
        // a repository's address: the app opens its Clone from git on it (`clone.dest` says where it goes), the rest kept as the first message
        Some(Word::Project(rest)) if crate::session::composer::clone_args(&rest).is_some() => {
            let (repo, first) = crate::session::composer::clone_args(&rest).unwrap_or_default();
            Ok(json!({"kind":"clone","repo":repo,"text":first}))
        }
        Some(Word::Project(rest)) => match crate::session::composer::project_args(&rest) {
            Err(e) => Err(err(e)),
            Ok(None) => Ok(json!({"kind":"project"})), // the app opens its Add project screen
            // made as the desktop's /project makes it (`project.new`, `empty`, the first message); `made`: the thread to open. A folder that holds something:
            // `exists` with the folder for an app that offers to add it as it is (`exists: true` in the request), else the refusal in words
            Ok(Some((path, first))) => {
                let r = hub.request_here(c, &json!({"id":0,"m":"project.new","p":{"path":path,"empty":true,"text":first}})).await.into_iter().find(|v| v["t"] == "reply").unwrap_or(Value::Null);
                if r["ok"] == true { return Ok(json!({"kind":"made","thread":r["thread"],"note":r["note"].as_str().unwrap_or("")})) }
                if r.get("errorCode").is_some() { return Err(super::err_from_rpc(&r)) }
                let why = r["error"].as_str().unwrap_or("The project could not be made.").to_string();
                match r["result"]["exists"].as_str() { Some(d) if p["exists"] == true => Ok(json!({"kind":"exists","path":d,"error":why})), _ => Err(err(why)) }
            }
        },
    }
}
// ---- dictation: the hub's `bots.voice`, the same ops the desktop sends (voice/session.rs); its `{"t":"voice"}` frames reach this socket as they are ----
async fn voice(hub: &Arc<Hub>, c: &mut Conn, m: &str, p: &Value) -> Result<Value, Value> {
    let mut q = p.clone();
    q["op"] = json!(match m { "voice.start" => "start", "voice.stop" => "stop", "voice.act" => "act", "voice.view" => "view", "voice.key" => "key", "voice.page" => "page", "voice.always" => "always", _ => "page-act" });
    if m == "voice.start" { q["src"] = json!("client") } // a phone records itself
    let mut r = rpc(hub, c, "bots.voice", q).await?;
    if let Some(o) = r.as_object_mut() { for k in ["t", "id", "ok"] { o.remove(k); } }
    Ok(r)
}

// ---- diff and review (the hub's git.diff and review.* requests, and the thread's review acts) ----
/// The Diff page's three requests (`review` has checked the thread): each the hub's own request of the same work, on a task of its own there
/// (files/mod.rs `code_page_apart`, `hunk_reply`; files/rv.rs `review.code`).
async fn code_review(hub: &Arc<Hub>, c: &mut Conn, m: &str, th: &str, p: &Value) -> Result<Value, Value> {
    match m {
        // The Diff page drawn from the hub's own reading of the diff (files/codeview.rs): `{thread, scope?: thread|unstaged|staged, context?}` →
        // `{review: {summary, scope, scopes, context, files:[{name, from, status, add, del, binary, acts, st?, lines:[{k, t, o, n, i?, g?, s?, c?, h?, a?, st?}]}], comments, held, open, undo}}`
        "viewer.review" => {
            let mut q = json!({"thread":th}); for k in ["scope", "context"] { if p.get(k).is_some() { q[k] = p[k].clone() } }
            rpc(hub, c, "git.review", q).await.map(result)
        }
        // Stage, Unstage or Discard a hunk, some of its lines (`lines`: their `i`) or a file (`hunk` ""), or Undo the last Discard:
        // `{thread, scope, context, action: stage|unstage|discard|undo, file, hunk, lines?}` → `{text, review}` (the page as it is after). A refusal
        // (the file moved on, nothing staged) is the error's text; the page is asked again by the client.
        "viewer.hunk" => {
            let mut q = json!({"thread":th}); for k in ["scope", "context", "action", "file", "hunk", "lines"] { if p.get(k).is_some() { q[k] = p[k].clone() } }
            if !matches!(s(p, "action"), "stage" | "unstage" | "discard" | "undo") { return Err(err("action: stage, unstage, discard or undo")) }
            rpc(hub, c, "git.hunk", q).await.map(result)
        }
        // A comment on lines of the diff and the review it is sent in (files/rv.rs `review.code`): `{thread, op: add|edit|resolve|reopen|drop|send, ...}` → `{id, sent?}`
        "review.code" => {
            let mut q = p.clone(); if let Some(o) = q.as_object_mut() { o.insert("thread".into(), json!(th)); }
            rpc(hub, c, "review.code", q).await.map(result)
        }
        _ => Err(err("unknown method")),
    }
}
async fn review(hub: &Arc<Hub>, c: &mut Conn, m: &str, p: &Value) -> Option<Result<Value, Value>> {
    let th = s(p, "thread");
    Some(async {
        if !known_any(hub, &*hub.model().await, th) { return Err(err("unknown thread")) }
        match m {
            "viewer.diff" => {
                let mut q = json!({"thread":th}); for k in ["from", "to"] { if p.get(k).is_some() { q[k] = p[k].clone() } }
                rpc(hub, c, "git.diff", q).await.map(result)
            }
            // the Diff page (feature "codereview"): in a function of its own, and boxed, so the older requests here carry none of its frame
            "viewer.review" | "viewer.hunk" | "review.code" => Box::pin(code_review(hub, c, m, th, p)).await,
            // the Diff header's Commit & push and PR (the desktop's `git` actions): the hub's git.act in the thread's folder, the message its title;
            // the answer's `text` is git's lines ("commit: …", "push: …", "pr: <url>" or "error: …"). No Revert from a phone; a linked machine's thread: not from here.
            "viewer.git" => {
                let action = s(p, "action");
                if !matches!(action, "commit_push" | "commit_push_pr") { return Err(err("action: commit_push or commit_push_pr")) }
                if machines::is_far(th) { return Err(err("Commit & push runs on the machine the thread is on.")) }
                // git's own words either way: a failure's are in its `result.text` too (files/mod.rs `git.act`), not in `error`
                let r = Box::pin(hub.request_here(c, &json!({"id":0,"m":"git.act","p":{"thread":th,"action":action}}))).await.into_iter().find(|v| v["t"] == "reply").ok_or_else(|| err("no answer"))?;
                let text = r["result"]["text"].as_str().or(r["error"].as_str()).unwrap_or("").trim().to_string();
                if r["ok"] == true { Ok(json!({"text":text})) } else { Err(err(if text.is_empty() { "error: git" } else { &text })) }
            }
            "review.page" => {
                let (page, mut q) = (s(p, "page"), json!({"thread":th}));
                match page {
                    "bom" => { for k in ["a", "b"] { if !s(p, k).is_empty() { q[k] = p[k].clone() } } rpc(hub, c, "review.bom", q).await.map(result) }
                    "checks" => { if !s(p, "commit").is_empty() { q["commit"] = p["commit"].clone() } q["trigger"] = json!("manual"); rpc(hub, c, "review.checks", q).await.map(result) }
                    // the newest release already made: its drawing package and files (a read; nothing is released from here)
                    "release" => rpc(hub, c, "review.released", q).await.map(result),
                    _ => Err(err("page: bom or checks")),
                }
            }
            "review.tick" => {
                let mut req = json!({"thread":th,"index":p["index"]});
                if let Some(done) = p.get("done").and_then(Value::as_bool) { req["done"] = json!(done); }
                rpc(hub, c, "review.tick", req).await.map(result)
            }
            "review.comment" => {
                let mut q = p.clone(); if let Some(o) = q.as_object_mut() { o.insert("thread".into(), json!(th)); }
                rpc(hub, c, "review.comment", q).await.map(|_| json!({}))
            }
            _ => { // review.list: this thread's review acts, all of them, from the agents' world (agents/world.rs `reviews`)
                let cs = crate::files::thread_comments(hub, th).await;
                Ok(json!({"comments":cs.iter().map(|c| json!({"id":c.id,"text":c.text,"by":c.by,"at":ms(c.at),"parent":c.parent,"resolved":c.resolved,"file":c.anchor.file,"layer":c.anchor.layer,"x":c.anchor.x,"y":c.anchor.y,"item":c.anchor.item,
                    "kind":c.anchor.kind,"side":c.anchor.code.side,"l0":c.anchor.code.l0,"l1":c.anchor.code.l1,"held":c.held})).collect::<Vec<_>>()}))
            }
        }
    }.await)
}

fn too_wide_plan_root(p: &std::path::Path) -> bool {
    let home = crate::plat::fs::canonicalize(std::path::Path::new(&crate::plat::dirs::home_or_empty())).ok();
    p.parent().is_none() || home.as_ref().map_or(false, |h| h == p)
}

fn check_plan_sidecar(roots: &[std::path::PathBuf], real_home: &std::path::Path, sidecar: &std::path::Path) -> Result<(), &'static str> {
    if let Ok(md) = std::fs::symlink_metadata(sidecar) {
        if md.file_type().is_symlink() {
            return Err("that routing plan is not shared");
        }
        let real_sidecar = crate::plat::fs::canonicalize(sidecar).map_err(|_| "that routing plan is not shared")?;
        if real_sidecar.starts_with(real_home) || !roots.iter().any(|r| real_sidecar.starts_with(r)) {
            return Err("that routing plan is not shared");
        }
    }
    Ok(())
}

fn check_browser_plan_path(roots: &[std::path::PathBuf], home: &std::path::Path, raw: &str) -> Result<(std::path::PathBuf, std::path::PathBuf), &'static str> {
    let full = crate::files::share::local_path(raw).ok_or("that path is not in a project")?;
    if std::fs::symlink_metadata(&full).is_ok_and(|md| md.file_type().is_symlink()) {
        return Err("that path is not shared");
    }
    let real = crate::plat::fs::canonicalize(&full).map_err(|_| "no such file or project")?;
    let real_home = crate::plat::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    if real.starts_with(&real_home) || !roots.iter().any(|r| real.starts_with(r)) {
        return Err("that path is not in a project");
    }
    let pcb_raw = if real.extension().and_then(|e| e.to_str()) == Some("kicad_pcb") {
        real.to_string_lossy().into_owned()
    } else {
        let dir = if real.is_dir() { real.as_path() } else { real.parent().unwrap_or(real.as_path()) };
        crate::files::kicad::project::read(&dir.to_string_lossy()).pcb
    };
    if pcb_raw.is_empty() {
        return Err("no KiCad board in this project");
    }
    let pcb_path = std::path::Path::new(&pcb_raw);
    if std::fs::symlink_metadata(pcb_path).is_ok_and(|md| md.file_type().is_symlink()) {
        return Err("that board is not shared");
    }
    let real_pcb = crate::plat::fs::canonicalize(pcb_path).map_err(|_| "no such board")?;
    if real_pcb.starts_with(&real_home) || !roots.iter().any(|r| real_pcb.starts_with(r)) {
        return Err("that board is not in a project");
    }
    if !real_pcb.parent().map_or(false, |p| roots.iter().any(|r| p.starts_with(r))) {
        return Err("that board is not in a project");
    }
    check_plan_sidecar(roots, &real_home, &pcb_path.with_extension("kicad_plan"))?;
    check_plan_sidecar(roots, &real_home, &real_pcb.with_extension("kicad_plan"))?;
    // the component groups beside the board (plan/place.rs), by the same rule
    check_plan_sidecar(roots, &real_home, &pcb_path.with_extension(crate::plan::place::EXT))?;
    check_plan_sidecar(roots, &real_home, &real_pcb.with_extension(crate::plan::place::EXT))?;
    Ok((real, real_pcb))
}

async fn sanitize_browser_plan_params(hub: &Arc<Hub>, m: &str, p: &Value) -> Result<Value, Value> {
    let raw = if !s(p, "pro").is_empty() { s(p, "pro") } else { s(p, "path") };
    if raw.is_empty() {
        if m == "plan.enable" {
            return Ok(p.clone());
        }
        return Err(err("pro (the project's .kicad_pro)"));
    }
    let (proj_roots, worktrees): (Vec<String>, Vec<String>) = {
        let g = hub.model().await;
        let prs = g.projects.values()
            .filter(|pr| !pr.removed && !pr.root.is_empty())
            .map(|pr| pr.root.clone())
            .collect();
        let wts = g.threads.values()
            .filter(|t| !t.deleted && !t.worktree.is_empty())
            .map(|t| t.worktree.clone())
            .collect();
        (prs, wts)
    };
    let mut raw_roots: Vec<String> = Vec::with_capacity(proj_roots.len() * 2 + worktrees.len());
    for pr in proj_roots {
        raw_roots.push(crate::files::kicad::canonical::design_root(&pr));
        raw_roots.push(pr);
    }
    for wt in worktrees {
        raw_roots.push(crate::files::kicad::canonical::design_root(&wt));
    }
    let mut roots = Vec::new();
    for r in raw_roots {
        if let Ok(c) = crate::plat::fs::canonicalize(std::path::Path::new(&r)) {
            if c.is_dir() && !roots.contains(&c) && !too_wide_plan_root(&c) {
                roots.push(c);
            }
        }
    }
    let (real, real_pcb) = check_browser_plan_path(&roots, &hub.cfg.home, raw).map_err(err)?;
    let mut q = p.clone();
    if let Some(o) = q.as_object_mut() {
        o.remove("pro");
        o.remove("path");
        if matches!(m, "plan.focus" | "plan.enable") && real.extension().and_then(|e| e.to_str()) != Some("kicad_pcb") {
            o.insert("pro".into(), json!(real.to_string_lossy()));
        } else {
            o.insert("path".into(), json!(real_pcb.to_string_lossy()));
        }
    }
    Ok(q)
}

fn limits_set_request(key: &str, val: &str) -> Result<(&'static str, Value, String), &'static str> {
    if key == "person.tz" {
        let z = val.trim();
        let stored = if z == "auto" { String::new() } else { z.to_string() };
        return Ok(("zone.set", json!({"zone": z}), stored));
    }
    let clean = match key {
        crate::agents::mcp::kicad_code::SETTING if matches!(val, "on" | "off") => val.to_owned(),
        crate::files::kicad::bloodroute::SETTING if matches!(val, "on" | "off") => val.to_owned(),
        k if k == crate::voice::AUTO_SEND && matches!(val, "on" | "off" | "") => {
            if val == "off" { "off".to_owned() } else { String::new() }
        }
        "kicad.engine" if matches!(val, "auto" | "blood" | "legacy") => val.to_owned(),
        "eda.backend" if matches!(val, "auto" | "kicad" | "tscircuit") => val.to_owned(),
        k if k == crate::agents::budget::DEFAULT_KEY => crate::agents::budget::validate_input(val)?,
        k if k == crate::agents::quota::FIVE_HOUR_KEY || k == crate::agents::quota::WEEKLY_KEY => {
            crate::agents::quota::validate_input(val)?
        }
        _ => return Err("key not allowed"),
    };
    Ok(("setting.set", json!({"key": key, "value": clean}), clean))
}

#[cfg(test)]
mod rail_tests {
    use super::rail_system;
    use std::{sync::{Barrier, atomic::{AtomicUsize, Ordering::SeqCst}}, time::{Duration, Instant}};

    #[test]
    fn one_walk_for_a_burst_then_another_after_expiry() {
        let now = Instant::now();
        let walks = AtomicUsize::new(0);
        for i in 0..12 {
            assert!(!rail_system("rail-burst", now + Duration::from_millis(i * 90), || {
                walks.fetch_add(1, SeqCst);
                false
            }));
        }
        assert_eq!(walks.load(SeqCst), 1);
        assert!(rail_system("rail-burst", Instant::now() + Duration::from_secs(1), || {
            walks.fetch_add(1, SeqCst);
            true
        }));
        assert_eq!(walks.load(SeqCst), 2);
    }

    #[test]
    fn a_stuck_walk_does_not_strand_new_callers_after_two_seconds() {
        use std::sync::mpsc::channel;
        let (started, waiting) = channel();
        let (release, blocked) = channel();
        let (reply, result) = channel();
        let now = Instant::now();
        let started_at = now - Duration::from_millis(2001);
        std::thread::scope(|scope| {
            let first = scope.spawn(move || rail_system("rail-stuck", started_at, || {
                started.send(()).unwrap();
                blocked.recv().unwrap();
                false
            }));
            waiting.recv().unwrap();
            scope.spawn(move || {
                let answer = rail_system("rail-stuck", now, || true);
                reply.send(answer).unwrap();
            });
            // Always release the original caller, even if the second joined it by mistake.
            let recovered = result.recv_timeout(Duration::from_secs(5));
            release.send(()).unwrap();
            assert!(!first.join().unwrap());
            assert_eq!(recovered, Ok(true));
            assert!(rail_system("rail-stuck", now, || panic!("old walk displaced the new answer")));
        });
    }

    #[test]
    fn simultaneous_rail_requests_share_only_their_own_root() {
        let start = Barrier::new(12);
        let walks = AtomicUsize::new(0);
        let now = Instant::now();
        std::thread::scope(|scope| {
            for _ in 0..12 {
                scope.spawn(|| {
                    start.wait();
                    assert!(rail_system("rail-same", now, || {
                        walks.fetch_add(1, SeqCst);
                        assert!(!rail_system("rail-other", now, || false));
                        true
                    }));
                });
            }
        });
        assert_eq!(walks.load(SeqCst), 1);
    }
}

#[cfg(test)]
mod pick_tests {
    #[test] fn onboarding_star_and_continue_require_trusted_desktop_web() {
        for action in ["ob-star", "ob-next"] {
            let p = json!({"web":true, "action":action});
            assert!(onboarding_account_pick("onboard.act", &p, false));
            assert!(!onboarding_account_pick("onboard.act", &p, true));
            assert!(!onboarding_account_pick("onboard.view", &p, false));
            assert!(!onboarding_account_pick("onboard.act", &json!({"action":action}), false));
        }
        assert!(!onboarding_account_pick("onboard.act", &json!({"web":true,"action":"ob-back"}), false));
    }

    #[test] fn only_an_account_method_is_a_google_accounts() {
        let act = |a: &str| serde_json::json!({"profile":"google:1","provider":"google","action":a});
        for a in ["remove", "add", "check", ""] { assert!(!super::googles("accounts.usage", &act(a)) && !super::googles("accounts.page", &act(a)), "{a}: a page a browser may read does nothing to an account"); }
        assert!(super::googles("account.act", &act("remove")) && super::googles("account.view", &act(""))); assert!(super::googles("account.act", &serde_json::json!({"provider":"google","action":"add"})));
        assert!(!super::googles("account.act", &serde_json::json!({"profile":"p1","action":"remove"})));
    }
    use super::*;

    #[test] fn browser_plan_path_is_confined_to_authorized_projects() {
        let base_guard = crate::plat::tmp::dir("ext-plan");
        let base = base_guard.path();
        let home = base.join("home");
        let proj = base.join("proj");
        let outside = base.join("outside");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let pro = proj.join("demo.kicad_pro");
        let pcb = proj.join("demo.kicad_pcb");
        let out_pcb = outside.join("secret.kicad_pcb");
        std::fs::write(&pro, "{}").unwrap();
        std::fs::write(&pcb, "(kicad_pcb)").unwrap();
        std::fs::write(&out_pcb, "(kicad_pcb)").unwrap();

        let roots = vec![crate::plat::fs::canonicalize(&proj).unwrap()];
        assert!(check_browser_plan_path(&roots, &home, pro.to_str().unwrap()).is_ok());
        assert!(check_browser_plan_path(&roots, &home, pcb.to_str().unwrap()).is_ok());
        assert!(check_browser_plan_path(&roots, &home, out_pcb.to_str().unwrap()).is_err());
        assert!(check_browser_plan_path(&roots, &home, &format!("{}/../outside/secret.kicad_pcb", proj.display())).is_err());
        assert!(check_browser_plan_path(&roots, &home, home.to_str().unwrap()).is_err());

        #[cfg(unix)]
        {
            let sidecar = proj.join("demo.kicad_plan");
            let outside_plan = outside.join("evil.kicad_plan");
            std::fs::write(&outside_plan, "{}").unwrap();
            std::os::unix::fs::symlink(&outside_plan, &sidecar).unwrap();
            assert!(check_browser_plan_path(&roots, &home, pro.to_str().unwrap()).is_err());

            // Symlinked .kicad_pcb alias inside project with malicious .kicad_plan beside it is also rejected
            let sub = proj.join("sub");
            std::fs::create_dir_all(&sub).unwrap();
            let sub_pro = sub.join("alias.kicad_pro");
            let sub_pcb = sub.join("alias.kicad_pcb");
            let sub_sidecar = sub.join("alias.kicad_plan");
            std::fs::write(&sub_pro, "{}").unwrap();
            std::os::unix::fs::symlink(&pcb, &sub_pcb).unwrap();
            std::os::unix::fs::symlink(&outside_plan, &sub_sidecar).unwrap();
            assert!(check_browser_plan_path(&roots, &home, sub_pro.to_str().unwrap()).is_err());
        }
    }

    #[test] fn picker_sections_of_carries_versioned_claude_labels_and_default_note() {
        let info = json!({
            "claude": ["opus", "haiku"],
            "probed": true,
            "about": {
                "claude": {
                    "cli": "2.1.357",
                    "labels": {
                        "default": "Default (recommended) \u{b7} claude-opus-5-6",
                        "opus": "Opus 5.6 \u{b7} claude-opus-5-6",
                        "haiku": "Haiku 4.5 \u{b7} claude-haiku-4-5-20251001"
                    },
                    "efforts": {"default": ["low", "high"], "haiku": []}
                }
            }
        });
        let models = crate::settings::models::all_value_of(&info);
        let out = picker_sections_of(&info, &models, "claude", "opus", "high", "", "approval-required");
        let choices = out["sections"][0]["choices"].as_array().unwrap();
        assert_eq!(choices[0]["label"], "default");
        assert_eq!(choices[0]["note"], "Default (recommended) \u{b7} claude-opus-5-6");
        assert_eq!(choices[1]["value"], "opus");
        assert_eq!(choices[1]["label"], "Opus 5.6 \u{b7} claude-opus-5-6");
        assert_eq!(choices[2]["value"], "haiku");
        assert_eq!(choices[2]["label"], "Haiku 4.5 \u{b7} claude-haiku-4-5-20251001");
    }

    #[test] fn limits_set_request_handles_voice_auto_send() {
        assert_eq!(limits_set_request("voice.auto_send", "off"), Ok(("setting.set", json!({"key": "voice.auto_send", "value": "off"}), "off".to_string())));
        assert_eq!(limits_set_request("voice.auto_send", "on"), Ok(("setting.set", json!({"key": "voice.auto_send", "value": ""}), String::new())));
        assert_eq!(limits_set_request("voice.auto_send", ""), Ok(("setting.set", json!({"key": "voice.auto_send", "value": ""}), String::new())));
        assert!(limits_set_request("voice.auto_send", "maybe").is_err());
    }

}
