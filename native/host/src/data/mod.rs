//! The phone data API (docs/PHONE-DATA.md, proto "data/1"): plain data over one WebSocket, no presenter and no view schema.
//! `/ws?data=1[&enc=json]&token=…` (the same auth and pairing as every socket; `enc=json` is text frames, otherwise binary CBOR with plain string keys).
//! Reads come from the model (`Model::page`, thread and project metadata) and the policy state; writes are the hub's own RPCs (`project.add`, `thread.create`,
//! `turn.start`, `ask.answer`, `turn.interrupt`) run as this connection; subscriptions turn committed log lines into
//! pushes (`thread`, `project`, `entry`, `turn`) for the lists and threads a connection asked for.
pub(crate) mod asks;
pub(crate) mod ext;
pub(crate) mod positional;
pub(crate) mod posted;
pub(crate) mod link;
mod live;
mod open;
pub mod term;
pub mod webpolicy;
pub mod layout;
pub mod machines;
mod previews;
mod previewtext;
pub(crate) mod previewfile;
pub(crate) use asks::AskIndex;
pub(crate) use previewtext::{reply_body, shown_text};
use previewtext::{clip, message_preview};
use crate::hub::{Conn, Hub, Out};
use crate::wire;
use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet, VecDeque}, sync::{Arc, Mutex}, time::Duration};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::{protocol::WebSocketConfig, Message};

pub const PROTO: &str = "data/1";
/// What this hub does beyond the base of data/1; a hub from before an addition does not list it (the app can warn instead of sending what would be dropped).
pub const FEATURES: &[&str] = &["images", "actions", "search", "models", "mentions", "bots", "notify", "viewers", "files", "browser", "browserTabs", "diff", "review", "codereview", "fold", "picker", "voice", "order", "layers", "onboard", "push", "settled", "commands", "work", "star", "accounts", "accounts.usage", "machines", "history", "terms", "links", "devices", "queue", "buy", "status", "subview", "find", "notifysettings", "ring", "hubOffer", "swarm", "sections", "telemetryNotice", "mcpsettings", "skillsettings", "fabprofile", "plan", "mgmt", "replyImages", "cats", "projectcard", "termChat", "copy", "reviewmode", "rail", "gerbers", "follow", "browserstart", "restarting", "fileLinks", "layout", "clone", "reply", "deflate", "open", "shell", "home", "fork", "blobs", "keptChunks", "threadContext", "noProvider", "projecthome", "ringnotes", "chats", "solidcraftWeb", "delete", "rail.project", "skillrefs", "look", "presence", "fleet", "tasks", "approvalcards", "memconflicts", "secondmachine", "seqDelta", "machineTerminal", "orderCancel", "voiceAttachments", "streamer", "sandbox", "glance", "widgets", "paras", "attachPictures", "startOnce", "spawnAttachments", "deleteTerms", "boxSelect", "agentActivity", "textMarks", "modelSet"];
/// The second-machine prompt as a client draws it (the object the desktop view carries as `shown.secondMachinePrompt`), null when there is
/// none: no bot, or no machine waiting for the person's yes or not-now.
async fn second_machine_prompt(hub: &Arc<Hub>) -> Value {
    let (_, bot) = crate::bots::api::uber_named(hub).await;
    if bot.is_empty() { return Value::Null }
    let here = crate::net::botnet::name().await;
    crate::present::fleet::prompts::second_machine_prompt_now(hub, &bot, &here).await.map_or(Value::Null, |p| json!(p))
}
/// The phone's conflict inbox for the current bot. Use the incremental bot fold
/// so a lists heartbeat does not reread the event log.
async fn memory_conflicts(hub: &Arc<Hub>) -> Value {
    let Some(bots) = crate::bots::api::of(hub) else { return Value::Null };
    let names = hub.mirrors().names();
    let here = crate::net::botnet::name().await;
    let world = bots.world_read().await;
    memory_conflicts_snapshot(&world.ub, &world.uber_bot(), &here, &names)
}

fn memory_conflicts_snapshot(
    state: &crate::state::State,
    bot: &str,
    here: &str,
    names: &[(String, String)],
) -> Value {
    let uid = state.settings.get("uber.uid").filter(|uid| !uid.is_empty())
        .map(String::as_str).unwrap_or(if bot.is_empty() { "uber" } else { bot });
    let cards = crate::present::fleet::mem_conflict::conflict_cards_of(state, uid, |mid| {
        if mid == "local" {
            here.to_owned()
        } else {
            names.iter().find(|(id, _)| id == mid).map_or_else(|| mid.to_owned(), |(_, name)| name.clone())
        }
    });
    json!({"memoryConflictUid": uid, "memoryConflicts": cards})
}
const ASK_SCAN: usize = 4000;

fn now_ms() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64) }
/// Event times are seconds (older logs) or milliseconds.
pub(super) fn ms(at: u64) -> u64 { if at < 100_000_000_000 { at * 1000 } else { at } }
fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
fn changed_fleet_update(info: &Value, sent: &mut String) -> Option<Value> {
    let raw = s(info, "fleet.update");
    if raw.is_empty() || raw == sent.as_str() { return None }
    // Remember malformed updates too, so the next tick won't retry them.
    raw.clone_into(sent);
    serde_json::from_str(raw).ok()
}

fn err<T: ToString>(e: T) -> Value { json!(e.to_string()) }
pub(crate) fn no_provider_err(why: &str) -> Value {
    json!({"message": why, "errorCode": crate::settings::provider_notice::SEND_GUARD_CODE})
}
pub(crate) fn err_from_rpc(r: &Value) -> Value {
    // (the apps show it as it is: never "null", an object's JSON or an empty banner)
    let e = &r["error"];
    let msg = e.as_str().or_else(|| e["message"].as_str()).map(str::trim).filter(|m| !m.is_empty()).unwrap_or("That did not work, and no reason was given.");
    if r.get("errorCode").is_some() || r.get("machine").is_some() || r.get("thread").is_some() {
        let mut obj = json!({"message": msg});
        if let Some(c) = r.get("errorCode") { obj["errorCode"] = c.clone(); }
        if let Some(m) = r.get("machine") { obj["machine"] = m.clone(); }
        if let Some(t) = r.get("thread") { obj["thread"] = t.clone(); }
        obj
    } else {
        json!(msg)
    }
}
fn err_reply(id: Value, e: Value) -> Value {
    if e.is_object()
        && e.get("code").is_none()
        && e.get("key").is_none()
        && (e.get("errorCode").is_some() || e.get("machine").is_some() || e.get("thread").is_some())
    {
        if let Some(msg) = e.get("message").and_then(Value::as_str) {
            let mut out = json!({"t":"reply","id":id,"ok":false,"error":msg});
            for k in ["errorCode", "machine", "thread"] {
                if let Some(v) = e.get(k) { out[k] = v.clone(); }
            }
            return out;
        }
    }
    json!({"t":"reply","id":id,"ok":false,"error":e})
}

// ---- plain CBOR (no key dictionary: the app's decoder knows nothing of the hub's) ----
fn head(out: &mut Vec<u8>, major: u8, n: u64) {
    let m = major << 5;
    match n { 0..=23 => out.push(m | n as u8), 24..=255 => { out.push(m | 24); out.push(n as u8) } 256..=65535 => { out.push(m | 25); out.extend((n as u16).to_be_bytes()) }
        65536..=4294967295 => { out.push(m | 26); out.extend((n as u32).to_be_bytes()) } _ => { out.push(m | 27); out.extend(n.to_be_bytes()) } }
}
pub fn cbor_plain(v: &Value, out: &mut Vec<u8>) {
    match v {
        Value::Null => out.push(0xf6), Value::Bool(b) => out.push(if *b { 0xf5 } else { 0xf4 }),
        Value::Number(n) => { if let Some(u) = n.as_u64() { head(out, 0, u) } else if let Some(i) = n.as_i64() { head(out, 1, (-1 - i) as u64) } else { out.push(0xfb); out.extend(n.as_f64().unwrap_or(0.0).to_be_bytes()) } }
        Value::String(t) => { head(out, 3, t.len() as u64); out.extend(t.as_bytes()) }
        Value::Array(xs) => { head(out, 4, xs.len() as u64); for x in xs { cbor_plain(x, out) } }
        Value::Object(o) => { head(out, 5, o.len() as u64); for (k, x) in o { head(out, 3, k.len() as u64); out.extend(k.as_bytes()); cbor_plain(x, out) } }
    }
}
fn pack(v: &Value, json_mode: bool) -> Message { if json_mode { Message::Text(v.to_string().into()) } else { let mut o = Vec::new(); cbor_plain(v, &mut o); Message::Binary(o.into()) } }

// ---- reading ----
/// Every ask still open, for the badge (push).
pub fn open_ask_total(hub: &Hub) -> u64 { with_ask_index(hub, |ix| ix.open.len() as u64) }
/// (ask, thread, zero-based opening line), oldest first.
pub(crate) fn open_ask_index(hub: &Hub) -> Vec<(String, String, usize)> {
    with_ask_index(hub, |ix| {
        let mut v: Vec<_> = ix.open.iter().map(|(a, (t, at))| (a.clone(), t.clone(), *at)).collect();
        v.sort_by_key(|x| x.2);
        v
    })
}
/// Read the index as far as replay got, leaving any unfinished tail for the next read.
fn with_ask_index<T>(hub: &Hub, read: impl FnOnce(&AskIndex) -> T) -> T {
    let (v, to_save) = {
        let mut ix = hub.ask_index.lock().unwrap();
        let n = hub.store.len();
        if ix.upto > n {
            *ix = AskIndex::default();
            ix.loaded = true;
        } else if ix.upto == 0 && !ix.loaded {
            ix.loaded = true;
            if let Some(loaded) = AskIndex::load(&hub.store) {
                if loaded.upto <= n {
                    *ix = loaded;
                }
            }
        }
        let start_upto = ix.upto;
        if ix.upto < n {
            let _ = hub.store.replay(ix.upto, n, |from, lines| ix.fold_batch(from, &lines));
        }
        let v = read(&ix);
        let to_save = (ix.upto >= start_upto + asks::COLD_SAVE_LINES).then(|| ix.clone());
        (v, to_save)
    };
    if let Some(snap) = to_save {
        snap.save(&hub.store);
    }
    v
}
/// Save `<home>/ckpt/asks.json` off-lock when the index has advanced enough past its last checkpoint.
pub(crate) fn save_ask_index_if_due(hub: &Hub) -> bool {
    let snap = {
        let ix = hub.ask_index.lock().unwrap();
        (ix.upto > 0 && crate::ckpt::due("asks", ix.upto)).then(|| ix.clone())
    };
    if let Some(snap) = snap {
        snap.save(&hub.store);
        true
    } else {
        false
    }
}
/// The thread of an ask still open.
pub fn ask_thread(hub: &Hub, ask: &str) -> Option<String> { open_ask_index(hub).into_iter().find(|(a, ..)| a == ask).map(|(_, t, _)| t) }
/// The folder a thread works in: its worktree, else its project's. Empty when it has neither.
pub(crate) fn thread_root(m: &crate::model::Model, thread: &str) -> String {
    let Some(t) = m.threads.get(thread) else { return String::new() };
    if !t.worktree.is_empty() { return t.worktree.clone() }
    m.projects.get(&t.project).filter(|p| !p.removed).map(|p| p.root.clone()).unwrap_or_default()
}
/// The entire request must fit in the notification. Orders, proposals, plans and
/// free-form input always require the full review UI.
pub(crate) fn quick_approval(hub: &Hub, root: &str, thread:&str, id:&str) -> Option<String> {
    if thread.is_empty() || id.is_empty() { return None }
    let (_,_,seq)=open_ask_index(hub).into_iter().find(|(a,t,_)| a==id && t==thread)?;
    let event:Value=serde_json::from_str(&hub.store.get(seq).ok()?).ok()?;
    let tool=s(&event,"tool");
    let detail=s(&event,"detail").trim();
    if s(&event,"kind")!="approval" || detail.is_empty() || !matches!(tool,"Edit"|"Write"|"Read"|"Bash") { return None }
    // one tap outside the app is only for what costs nothing to allow
    if crate::push::risk::risk("approval", tool, detail, root) != crate::push::risk::Risk::Low { return None }
    let text=format!("{tool}: {detail}");
    (text.chars().count()<=64 && !text.chars().any(char::is_control)).then_some(text)
}
/// An open ask's kind and what allowing it can cost (`push/risk.rs`); both empty when it is closed.
pub(crate) fn ask_risk(hub: &Hub, root: &str, id: &str) -> (String, &'static str) {
    if id.is_empty() { return Default::default() }
    let Some((_, _, seq)) = open_ask_index(hub).into_iter().find(|(a, ..)| a == id) else { return Default::default() };
    let e: Value = hub.store.get(seq).ok().and_then(|l| serde_json::from_str(&l).ok()).unwrap_or(Value::Null);
    (s(&e, "kind").to_string(), crate::push::risk::risk(s(&e, "kind"), s(&e, "tool"), s(&e, "detail"), root).word())
}
/// Whether `thread` currently has any open ask.
pub fn thread_has_open_ask(hub: &Hub, thread: &str) -> bool { open_ask_index(hub).into_iter().any(|(_, t, _)| t == thread) }
pub(crate) fn open_ask_counts(hub: &Hub) -> HashMap<String, u64> {
    let threads = with_ask_index(hub, |ix| {
        ix.open.values().map(|(th, _)| th.clone()).collect::<Vec<_>>()
    });
    let mut m = HashMap::new();
    for th in threads { *m.entry(th).or_insert(0) += 1 }
    m
}
fn open_ask_counts_sig(hub: &Hub) -> u64 {
    use std::hash::{Hash, Hasher};
    with_ask_index(hub, |ix| {
        let mut acc: u64 = 0;
        let mut cnt: u64 = 0;
        for (aid, (th, _)) in &ix.open {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            aid.hash(&mut h);
            th.hash(&mut h);
            acc = acc.wrapping_add(h.finish());
            cnt += 1;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        cnt.hash(&mut h);
        acc.hash(&mut h);
        h.finish()
    })
}
/// (pinned, on the Settled shelf, when it was settled in unix ms): the desktop's own shelf (shelf.rs: a manual settle or an unsettle wins over the clock, a snooze is not a settle).
pub(crate) fn shelf_flags(t: &crate::state::Thread) -> (bool, bool, u64) {
    let settled = crate::shelf::shelf_of(t) == crate::shelf::Shelf::Settled;
    (t.pinned, settled, if settled { ms(t.settled_at) } else { 0 })
}
pub(super) fn flags_of(id: &str) -> (bool, bool, u64) { crate::statehost::policies().and_then(|p| p.with_state(|st| st.threads.get(id).map(shelf_flags))).flatten().unwrap_or((false, false, 0)) }
/// A setting of the policy state ("" when unset or the state is not up).
fn setting_of(k: &str) -> String { crate::statehost::policies().and_then(|p| p.with_state(|st| st.settings.get(k).cloned())).flatten().unwrap_or_default() }
/// Why `thread.create` refuses the Scratch project: its chats are kept (Conversation history) and open as they were, but no new one starts there.
pub(crate) const SCRATCH_CLOSED: &str = "New chats start in a project. The chats with no project are kept as they are.";
/// A thread's row preview, kept with the thread's tip (`Model::tip`): read from the log only when the thread has had an entry since (every list read a page of
/// every thread's log before). One table per log, bounded.
static PREVIEWS: std::sync::LazyLock<Mutex<HashMap<(std::path::PathBuf, String), ((usize, u32, usize, u32), String)>>> = std::sync::LazyLock::new(Default::default);
/// Lightweight snapshot of a local thread captured under a brief `model.read` guard.
/// All `DiskModel` preads (`preview_snap`), store hydration, policy reads, and filesystem checks run after the guard is dropped.
pub(super) struct ThreadSnap {
    meta: crate::model::ThreadMeta,
    tip: (usize, u32, usize, u32),
    preview: Option<String>,
    preview_snap: Option<crate::model::ThreadEntsSnap>,
}
impl ThreadSnap {
    pub(super) fn capture(store_path: &std::path::Path, m: &crate::model::Model, id: &str) -> Option<Self> {
        let t = m.threads.get(id).filter(|t| !t.deleted)?;
        let tip = m.tip(id);
        let key = (store_path.to_path_buf(), id.to_string());
        let preview = PREVIEWS.lock().unwrap().get(&key).filter(|(t0, _)| *t0 == tip).map(|(_, p)| p.clone());
        let preview_snap = if preview.is_none() { Some(m.preview_snap(id)) } else { None };
        Some(Self { meta: t.clone(), tip, preview, preview_snap })
    }
    /// Snapshots cached `(tip, preview)` entries for `ids` under a single `PREVIEWS` lock
    /// BEFORE acquiring `model.read`, reusing one `(PathBuf, String)` lookup key.
    pub(super) fn snapshot_previews<'a>(
        store_path: &std::path::Path,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> HashMap<String, ((usize, u32, usize, u32), String)> {
        let mut out = HashMap::new();
        let mut key = (store_path.to_path_buf(), String::new());
        let kept = PREVIEWS.lock().unwrap();
        if kept.is_empty() {
            return out;
        }
        for id in ids {
            if out.contains_key(id) { continue }
            key.1.clear();
            key.1.push_str(id);
            if let Some(entry) = kept.get(&key) {
                out.insert(id.to_string(), entry.clone());
            }
        }
        out
    }
    /// Captures thread snapshots under `model.read` into `out` using pre-snapshotted `cached_previews`
    /// with ZERO `PREVIEWS` locking and ZERO `PathBuf` allocations.
    pub(super) fn capture_many_with_previews_into<'a>(
        m: &crate::model::Model,
        ids: impl IntoIterator<Item = &'a str>,
        cached_previews: &HashMap<String, ((usize, u32, usize, u32), String)>,
        out: &mut HashMap<String, Self>,
    ) {
        for id in ids {
            if out.contains_key(id) { continue }
            let Some(t) = m.threads.get(id).filter(|t| !t.deleted) else { continue };
            let tip = m.tip(id);
            let preview = cached_previews.get(id).filter(|(t0, _)| *t0 == tip).map(|(_, p)| p.clone());
            let preview_snap = if preview.is_none() { Some(m.preview_snap(id)) } else { None };
            out.insert(id.to_string(), Self { meta: t.clone(), tip, preview, preview_snap });
        }
    }
    /// Captures thread snapshots under `model.read` using pre-snapshotted `cached_previews`
    /// with ZERO `PREVIEWS` locking and ZERO `PathBuf` allocations.
    pub(super) fn capture_many_with_previews<'a>(
        m: &crate::model::Model,
        ids: impl IntoIterator<Item = &'a str>,
        cached_previews: &HashMap<String, ((usize, u32, usize, u32), String)>,
    ) -> HashMap<String, Self> {
        let mut out = HashMap::new();
        Self::capture_many_with_previews_into(m, ids, cached_previews, &mut out);
        out
    }
    pub(super) fn capture_many<'a>(store_path: &std::path::Path, m: &crate::model::Model, ids: impl IntoIterator<Item = &'a str>) -> HashMap<String, Self> {
        let id_list: Vec<&'a str> = ids.into_iter().collect();
        let cached = Self::snapshot_previews(store_path, id_list.iter().copied());
        Self::capture_many_with_previews(m, id_list, &cached)
    }
}
fn preview_from_snap(hub: &Hub, id: &str, snap: &ThreadSnap) -> String {
    if let Some(p) = &snap.preview { return p.clone() }
    let Some(s) = &snap.preview_snap else { return String::new() };
    previews::read(&hub.store, vec![previews::Want::new(id, snap.tip, s.clone(), &snap.meta)]).pop().map(|(_, p)| p).unwrap_or_default()
}
/// Lightweight snapshot of local projects captured under a brief `model.read` guard.
pub(super) struct ProjectSnap {
    title: String,
    root: String,
    /// Populated only when `statehost::policies()` is None (startup / unit-test fallback).
    fallback_threads: Vec<(String, bool, u64)>,
}
pub(super) fn capture_projects(m: &crate::model::Model) -> HashMap<String, ProjectSnap> {
    let need_fallback = crate::statehost::policies().is_none();
    let mut out: HashMap<String, ProjectSnap> = m.projects.iter()
        .filter(|(id, p)| !p.removed && *id != crate::sidebar::SCRATCH && !crate::sidebar::is_chats(id))
        .map(|(id, p)| (id.clone(), ProjectSnap { title: p.title.clone(), root: p.root.clone(), fallback_threads: Vec::new() }))
        .collect();
    if need_fallback {
        for (tid, t) in &m.threads {
            if t.deleted { continue }
            if let Some(ps) = out.get_mut(&t.project) {
                ps.fallback_threads.push((tid.clone(), t.archived, t.activity.max(t.created)));
            }
        }
    }
    out
}
#[derive(Default)]
pub(super) struct ThreadRowState {
    pinned: bool,
    settled: bool,
    settled_at: u64,
    model: String,
    effort: String,
    runtime: String,
    plan_mode: Value,
    combo_short: String,
    chip_reset_at: Option<u64>,
    status: String,
    pin_order: u64,
    swarm: String,
    speed: String,
    parent: String,
    fork_of: String,
    usage: String,
    suggest: String,
    run_hidden: bool,
}

#[derive(Default)]
pub(super) struct ThreadRowBatch {
    rows: HashMap<String, ThreadRowState>,
    models_info: Option<std::sync::Arc<Value>>,
}

impl ThreadRowBatch {
    /// Reads per-thread policy/signal/combo state for all local `ids` in bounded `state.read` chunks
    /// (at most 256 IDs per lock hold so large `shell.sync` / `threads.list` batches never starve `state.write`).
    pub(super) fn build(hub: &Hub, ids: &[String]) -> Self {
        Self::build_chunks(hub, ids.len(), ids.chunks(256))
    }

    fn build_chunks<'a>(hub: &Hub, count: usize, chunks: impl Iterator<Item = &'a [String]>) -> Self {
        let models_info = Some(crate::settings::models::info_value());
        if count == 0 {
            return Self { rows: HashMap::new(), models_info };
        }
        let Some(policy) = crate::statehost::policy_for(hub) else {
            return Self { rows: HashMap::new(), models_info };
        };
        let now_s = crate::hub::now_ms() / 1000;
        let mut rows = HashMap::with_capacity(count);
        let mut kbuf = String::with_capacity(64);
        let (mut saw_on, mut saw_off) = (false, false);
        for chunk in chunks {
            let filled = policy.with_state(|st| {
                let mut combo = crate::present::keys::ComboCache::new(st, now_s);
                let suggest_enabled = crate::present::suggest::on(
                    st.settings.get(crate::present::suggest::ON).map(String::as_str).unwrap_or(""),
                );
                if suggest_enabled { saw_on = true } else { saw_off = true }
                let get_prefixed = |prefix: &str, id: &str, kbuf: &mut String| -> String {
                    kbuf.clear();
                    kbuf.push_str(prefix);
                    kbuf.push_str(id);
                    st.settings.get(kbuf.as_str()).cloned().unwrap_or_default()
                };
                for id in chunk {
                    if rows.contains_key(id) { continue }
                    let t_opt = st.threads.get(id);
                    let (pinned, settled, settled_at) = t_opt.map(shelf_flags).unwrap_or((false, false, 0));
                    let model = t_opt.map_or(String::new(), |t| t.model.clone());
                    let effort = get_prefixed("effort.", id, &mut kbuf);
                    let runtime = st.runtime.get(id).cloned().unwrap_or_default();
                    let plan_mode = crate::present::keys::plan_mode_with_buf(st, id, &mut kbuf);
                    let (combo_short, chip_reset_at) = combo.short_and_reset_for(st, id, &mut kbuf);
                    let status = t_opt.map_or("", |t| crate::signal::display_name_of_thread(st, crate::signal::of_thread_ref(st, id, t), id, t)).to_string();
                    let pin_order = if pinned { crate::sidebar::pin_place(st, id) } else { 0 };
                    let swarm = st.swarm_of.get(id).cloned().unwrap_or_default();
                    let speed = get_prefixed("speed.", id, &mut kbuf);
                    let parent = get_prefixed("thread.parent.", id, &mut kbuf);
                    let fork_of = get_prefixed("fork.", id, &mut kbuf);
                    let usage = get_prefixed("usage.", id, &mut kbuf);
                    let suggest = crate::present::suggest::shown_with_buf(st, id, suggest_enabled, &mut kbuf).unwrap_or("").to_string();
                    let run_hidden = crate::state::is_mail_run_id(id) || st.run_hidden(id);
                    rows.insert(id.clone(), ThreadRowState { pinned, settled, settled_at, model, effort, runtime, plan_mode, combo_short, chip_reset_at, status, pin_order, swarm, speed, parent, fork_of, usage, suggest, run_hidden });
                }
            });
            if filled.is_none() {
                rows.clear();
                break;
            }
        }
        // The switch applies to the whole reply. If it changed during the read,
        // omit suggestions until the next list, without extending the state lock.
        if saw_on && saw_off {
            for row in rows.values_mut() { row.suggest.clear() }
        }
        Self { rows, models_info }
    }

    pub(super) fn is_run_hidden(&self, id: &str) -> bool {
        crate::state::is_mail_run_id(id) || self.rows.get(id).is_some_and(|r| r.run_hidden)
    }
}

pub(super) fn thread_json_batched_from_snap(hub: &Hub, id: &str, snap: &ThreadSnap, asks: &HashMap<String, u64>, batch: &ThreadRowBatch) -> Value {
    let t = &snap.meta;
    let waiting = asks.get(id).copied().unwrap_or(0);
    let state = if waiting > 0 { "asking" } else { match t.turn.as_str() { "running" => "working", "failed" => "failed", _ => "idle" } };
    let preview = preview_from_snap(hub, id, snap);
    let st = batch.rows.get(id);
    let (pinned, settled, settled_at) = st.map_or((false, false, 0), |s| (s.pinned, s.settled, s.settled_at));
    let raw_model = st.filter(|s| !s.model.is_empty()).map_or_else(|| t.model.clone(), |s| s.model.clone());
    let model = crate::settings::models::sanitize_model(&t.provider, &raw_model, batch.models_info.as_deref());
    let effort = st.map_or("", |s| s.effort.as_str());
    let runtime = st.map_or("", |s| s.runtime.as_str());
    let chip = st.map(|s| s.combo_short.as_str()).filter(|c| !c.is_empty()).map(str::to_string).unwrap_or_else(|| ext::chip(&t.provider, &model, effort));
    let mut row = json!({"id":id,"project":t.project,"title":t.title,"state":state,"updatedAt":ms(t.activity.max(t.created)),"pinned":pinned,"pinOrder":st.map_or(0, |s| s.pin_order),"settled":settled,"settledAt":settled_at,"archived":t.archived,
        "provider":t.provider,"model":model,"effort":effort,"speed":st.map_or("", |s| s.speed.as_str()),"runtime":runtime,"chip":chip,"preview":preview,"waiting":waiting,"status":st.map_or("", |s| s.status.as_str()),"parent":st.map_or("", |s| s.parent.as_str()),"history":t.project == crate::sidebar::SCRATCH,"bot":crate::bots::own::owner(&t.project).unwrap_or_default(),"chat":t.project == crate::sidebar::CHATS,"swarm":st.map_or("", |s| s.swarm.as_str()),
        "memory":crate::bots::recall::progress::shown(&hub.cfg.home, id).unwrap_or(Value::Null)});
    if let Some(at) = st.and_then(|s| s.chip_reset_at) { row["chipResetAt"] = json!(at) }
    if let Some(pm) = st.map(|s| &s.plan_mode) {
        if !pm.is_null() && pm["phase"] != "off" { row["planMode"] = pm.clone(); }
    }
    if let Some(f) = st.map(|s| s.fork_of.as_str()).filter(|f| !f.is_empty()) { row["forkOf"] = json!(f); }
    if let Some(u) = st.map(|s| s.usage.as_str()).filter(|u| !u.is_empty()) { with_ctx(&mut row, u); }
    if let Some(p) = st.map(|s| s.suggest.as_str()).filter(|p| !p.is_empty()) { row["suggest"] = json!(p) }
    row
}

pub(super) fn thread_json_from_snap(hub: &Hub, id: &str, snap: &ThreadSnap, asks: &HashMap<String, u64>) -> Value {
    let t = &snap.meta;
    let waiting = asks.get(id).copied().unwrap_or(0);
    let state = if waiting > 0 { "asking" } else { match t.turn.as_str() { "running" => "working", "failed" => "failed", _ => "idle" } };
    // what was last said, not the last tool call or a design step's record; a thread with only activity shows nothing
    let preview = preview_from_snap(hub, id, snap);
    // a model chosen within the provider is a ModesSet (the policy state), a switch of provider a ProviderSet (the model's fold)
    // `status`: the sidebar dot's word (signal.rs, children's work included): "finished" is the desktop's green dot, a turn done and not yet settled
    let read_st = |st: &crate::state::State| {
        let t_opt = st.threads.get(id);
        let (pinned, settled, settled_at) = t_opt.map(shelf_flags).unwrap_or((false, false, 0));
        let pin_order = if pinned { crate::sidebar::pin_place(st, id) } else { 0 };
        let combo = crate::present::keys::combo_of(st, id, crate::hub::now_ms() / 1000);
        ThreadRowState {
            pinned,
            settled,
            settled_at,
            model: t_opt.map_or(String::new(), |t| t.model.clone()),
            effort: st.settings.get(&format!("effort.{id}")).cloned().unwrap_or_default(),
            runtime: st.runtime.get(id).cloned().unwrap_or_default(),
            plan_mode: crate::present::keys::plan_mode(st, id),
            combo_short: combo["short"].as_str().unwrap_or("").to_string(),
            chip_reset_at: combo["resets_at"].as_u64(),
            status: t_opt.map_or("", |t| crate::signal::display_name_of_thread(st, crate::signal::of_thread_ref(st, id, t), id, t)).to_string(),
            pin_order,
            swarm: st.swarm_of.get(id).cloned().unwrap_or_default(),
            speed: st.settings.get(&format!("speed.{id}")).cloned().unwrap_or_default(),
            parent: st.settings.get(&format!("thread.parent.{id}")).cloned().unwrap_or_default(),
            fork_of: st.settings.get(&format!("fork.{id}")).cloned().unwrap_or_default(),
            usage: st.settings.get(&format!("usage.{id}")).cloned().unwrap_or_default(),
            suggest: crate::present::suggest::shown(st, id).unwrap_or("").to_string(),
            run_hidden: false,
        }
    };
    let s = crate::statehost::policy_for(hub).and_then(|p| p.with_state(read_st)).unwrap_or_default();
    let raw_model = if s.model.is_empty() { t.model.clone() } else { s.model };
    let model = crate::settings::models::sanitize_model_now(&t.provider, &raw_model);
    // the composer's one chip: the model and what the account has left (present/keys.rs `combo`, its short form: a phone's row has room for about 20 characters;
    // the picker's title says it all)
    let chip = if !s.combo_short.is_empty() { s.combo_short } else { ext::chip(&t.provider, &model, &s.effort) };
    let mut row = json!({"id":id,"project":t.project,"title":t.title,"state":state,"updatedAt":ms(t.activity.max(t.created)),"pinned":s.pinned,"pinOrder":s.pin_order,"settled":s.settled,"settledAt":s.settled_at,"archived":t.archived,
        "provider":t.provider,"model":model,"effort":s.effort,"speed":s.speed,"runtime":s.runtime,"chip":chip,"preview":preview,"waiting":waiting,"status":s.status,"parent":s.parent,"history":t.project == crate::sidebar::SCRATCH,"bot":crate::bots::own::owner(&t.project).unwrap_or_default(),"chat":t.project == crate::sidebar::CHATS,"swarm":s.swarm,
        // infinite context (bots/recall/progress.rs): how far its memory is written, the composer's bar; null for a thread without it
        "memory":crate::bots::recall::progress::shown(&hub.cfg.home, id).unwrap_or(Value::Null)});
    if let Some(at) = s.chip_reset_at { row["chipResetAt"] = json!(at) }
    if !s.plan_mode.is_null() && s.plan_mode["phase"] != "off" { row["planMode"] = s.plan_mode; }
    if !s.fork_of.is_empty() { row["forkOf"] = json!(s.fork_of); }
    if !s.usage.is_empty() { with_ctx(&mut row, &s.usage); }
    if !s.suggest.is_empty() { row["suggest"] = json!(s.suggest) } // the empty box's ghost text (present/suggest.rs); left out without one
    row
}
/// How full the thread's context is, as the desktop composer's "ctx N%" (present/tokstats.rs `chip`, setting `usage.<id>` = "used/window"):
/// `ctxPct` 0..=100, left out while the window is not known.
fn with_ctx(row: &mut Value, usage: &str) {
    let n = |i: usize| usage.split('/').nth(i).and_then(|x| x.trim().parse::<u64>().ok()).unwrap_or(0);
    let (used, window) = (n(0), n(1));
    if used > 0 && window > 0 { row["ctxPct"] = json!((used * 100 / window).min(100)) }
}
pub(crate) fn run_hidden(thread: &str) -> bool {
    crate::state::is_mail_run_id(thread)
        || crate::statehost::policies().and_then(|p| p.with_state(|st| st.run_hidden(thread))).unwrap_or(false)
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct LocalProjStatsKey {
    state_id: u64,
    proj_id: String,
    proj_rev: u64,
    global_rev: u64,
}

#[derive(Clone, Debug)]
struct LocalProjBaseStats {
    count: usize,
    settled: usize,
    updated: u64,
    pick: String,
    color_set: String,
    icon_set: String,
}

const LOCAL_PROJ_STATS_CACHE_CAP: usize = 1024;
static LOCAL_PROJ_STATS_CACHE: std::sync::LazyLock<Mutex<HashMap<LocalProjStatsKey, LocalProjBaseStats>>> =
    std::sync::LazyLock::new(Default::default);
#[cfg(test)]
static LOCAL_PROJ_STATS_HITS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static LOCAL_PROJ_STATS_MISSES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
pub(crate) fn local_proj_stats_cache_clear() {
    LOCAL_PROJ_STATS_CACHE.lock().unwrap().clear();
    LOCAL_PROJ_STATS_HITS.store(0, std::sync::atomic::Ordering::Relaxed);
    LOCAL_PROJ_STATS_MISSES.store(0, std::sync::atomic::Ordering::Relaxed);
}

fn project_base_stats_in_state(st: &crate::state::State, id: &str) -> LocalProjBaseStats {
    let mut count = 0usize;
    let mut settled = 0usize;
    let mut updated = 0u64;
    for tid in st.pebble.project_visible_thread_ids(id) {
        let Some(t) = st.threads.get(tid) else { continue };
        if t.deleted || st.run_hidden(tid) { continue }
        if !t.archived {
            count += 1;
            if shelf_flags(t).1 { settled += 1; }
        }
        updated = updated.max(t.activity.max(t.created));
    }
    let pick = st.settings.get(&format!("project.pick.{id}")).cloned().unwrap_or_default();
    let color_set = st.settings.get(&format!("project.color.{id}")).cloned().unwrap_or_default();
    let icon_set = st.settings.get(&format!("project.icon.{id}")).cloned().unwrap_or_default();
    LocalProjBaseStats { count, settled, updated, pick, color_set, icon_set }
}

fn project_stats_in_state(st: &crate::state::State, id: &str, asks: &HashMap<String, u64>) -> (usize, usize, u64, u64, String, String, String) {
    let base = project_base_stats_in_state(st, id);
    let mut waiting = 0u64;
    for (tid, &n) in asks {
        if n == 0 { continue }
        if let Some(t) = st.threads.get(tid) {
            if t.project == id && !t.deleted && !st.run_hidden(tid) {
                waiting += n;
            }
        }
    }
    (base.count, base.settled, base.updated, waiting, base.pick, base.color_set, base.icon_set)
}

/// Computes per-project stats for `ids` in one `state.read` pass, reusing `LOCAL_PROJ_STATS_CACHE`
/// keyed on `(state_id, proj_id, proj_sidebar_rev(id), proj_sidebar_global_rev)`.
/// `waiting` is aggregated in O(|asks|) and live-swarm `updated` in O(|live_swarm_threads|),
/// so changing 1 project's threads hits cache in O(1) for the remaining projects.
fn project_stats_batch_in_state<'a>(
    st: &crate::state::State,
    ids: &[&'a String],
    asks: &HashMap<String, u64>,
) -> Vec<(&'a String, (usize, usize, u64, u64, String, String, String))> {
    let mut waiting_by_proj: HashMap<&str, u64> = HashMap::new();
    for (tid, &n) in asks {
        if n == 0 { continue }
        if let Some(t) = st.threads.get(tid) {
            if !t.deleted && !st.run_hidden(tid) {
                *waiting_by_proj.entry(t.project.as_str()).or_insert(0) += n;
            }
        }
    }
    let mut live_swarm_updated: HashMap<&str, u64> = HashMap::new();
    for r in st.rooms_nav.values() {
        if !r.swarm() || !r.swarm_live() { continue }
        for tid in &r.threads {
            if let Some(t) = st.threads.get(tid) {
                if !t.deleted && !st.run_hidden(tid) {
                    let ts = t.activity.max(t.created);
                    let e = live_swarm_updated.entry(t.project.as_str()).or_insert(0);
                    if ts > *e { *e = ts; }
                }
            }
        }
    }
    let global_rev = st.proj_sidebar_global_rev;
    let state_id = st.state_id.0;
    let mut bases: Vec<Option<LocalProjBaseStats>> = Vec::with_capacity(ids.len());
    let mut keys: Vec<LocalProjStatsKey> = Vec::with_capacity(ids.len());
    {
        let cache = LOCAL_PROJ_STATS_CACHE.lock().unwrap();
        for &id in ids {
            let key = LocalProjStatsKey {
                state_id,
                proj_id: id.clone(),
                proj_rev: st.proj_sidebar_rev(id),
                global_rev,
            };
            if let Some(hit) = cache.get(&key) {
                #[cfg(test)]
                LOCAL_PROJ_STATS_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                bases.push(Some(hit.clone()));
            } else {
                #[cfg(test)]
                LOCAL_PROJ_STATS_MISSES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                bases.push(None);
            }
            keys.push(key);
        }
    }
    let mut to_insert: Vec<(LocalProjStatsKey, LocalProjBaseStats)> = Vec::new();
    for (i, slot) in bases.iter_mut().enumerate() {
        if slot.is_none() {
            let computed = project_base_stats_in_state(st, ids[i]);
            to_insert.push((keys[i].clone(), computed.clone()));
            *slot = Some(computed);
        }
    }
    if !to_insert.is_empty() {
        let mut cache = LOCAL_PROJ_STATS_CACHE.lock().unwrap();
        if cache.len() + to_insert.len() > LOCAL_PROJ_STATS_CACHE_CAP {
            cache.retain(|k, _| k.state_id == state_id && k.global_rev == global_rev);
            if cache.len() + to_insert.len() > LOCAL_PROJ_STATS_CACHE_CAP {
                cache.clear();
            }
        }
        for (k, v) in to_insert {
            cache.insert(k, v);
        }
    }
    ids.iter().zip(bases).map(|(&id, base)| {
        let b = base.unwrap();
        let updated = b.updated.max(live_swarm_updated.get(id.as_str()).copied().unwrap_or(0));
        let waiting = waiting_by_proj.get(id.as_str()).copied().unwrap_or(0);
        (id, (b.count, b.settled, updated, waiting, b.pick, b.color_set, b.icon_set))
    }).collect()
}

/// Cheap order-independent signature of everything in `State` that can affect local project rows
/// (`st.projects` metadata, per-project `proj_sidebar_rev`, `proj_sidebar_global_rev`, live-swarm
/// thread activity, and open `st.asks`). Runs in O(|projects| + |live_swarm_threads| + |asks|)
/// so `far_pushes` skips `model.read`, `build_local_project_rows`, and `with_far` on `RoomPosted` /
/// `RoomSet` / `BotSet` / `sidebar.*` churn.
fn local_projects_signature_in_state(st: &crate::state::State) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut proj_acc: u64 = 0;
    let mut proj_cnt: u64 = 0;
    for (id, p) in &st.projects {
        if p.removed || id == crate::sidebar::SCRATCH || crate::sidebar::is_chats(id) { continue }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        id.hash(&mut h);
        p.title.hash(&mut h);
        p.root.hash(&mut h);
        st.proj_sidebar_rev(id).hash(&mut h);
        proj_acc = proj_acc.wrapping_add(h.finish());
        proj_cnt += 1;
    }
    let mut swarm_acc: u64 = 0;
    for r in st.rooms_nav.values() {
        if !r.swarm() || !r.swarm_live() { continue }
        for tid in &r.threads {
            if let Some(t) = st.threads.get(tid) {
                if !t.deleted && !st.run_hidden(tid) {
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    tid.hash(&mut h);
                    t.project.hash(&mut h);
                    t.activity.max(t.created).hash(&mut h);
                    swarm_acc = swarm_acc.wrapping_add(h.finish());
                }
            }
        }
    }
    let mut ask_acc: u64 = 0;
    let mut ask_cnt: u64 = 0;
    for (aid, (tid, open)) in &st.asks {
        if !*open { continue }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        aid.hash(&mut h);
        tid.hash(&mut h);
        ask_acc = ask_acc.wrapping_add(h.finish());
        ask_cnt += 1;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    st.state_id.0.hash(&mut h);
    st.proj_sidebar_global_rev.hash(&mut h);
    proj_cnt.hash(&mut h);
    proj_acc.hash(&mut h);
    swarm_acc.hash(&mut h);
    ask_cnt.hash(&mut h);
    ask_acc.hash(&mut h);
    h.finish()
}

fn local_projects_signature(hub: &Hub) -> Option<u64> {
    crate::statehost::policy_for(hub).and_then(|pol| pol.with_state(local_projects_signature_in_state))
}

fn project_stats_fallback(p: &ProjectSnap, id: &str, asks: &HashMap<String, u64>) -> (usize, usize, u64, u64, String, String, String) {
    let mut count = 0usize;
    let mut settled = 0usize;
    let mut updated = 0u64;
    let mut waiting = 0u64;
    for (tid, archived, ts) in &p.fallback_threads {
        if run_hidden(tid) { continue }
        if !*archived {
            count += 1;
            if flags_of(tid).1 { settled += 1; }
        }
        updated = updated.max(*ts);
        waiting += asks.get(tid).copied().unwrap_or(0);
    }
    (count, settled, updated, waiting, setting_of(&format!("project.pick.{id}")), setting_of(&format!("project.color.{id}")), setting_of(&format!("project.icon.{id}")))
}

fn format_project_row(id: &str, p: &ProjectSnap, stats: (usize, usize, u64, u64, String, String, String)) -> Value {
    format_project_row_with(id, p, stats, false)
}

fn format_project_row_with(id: &str, p: &ProjectSnap, stats: (usize, usize, u64, u64, String, String, String), nonblocking: bool) -> Value {
    let (count, settled, updated, waiting, pick, color_set, icon_set) = stats;
    let color = crate::present::badge::color_eff(&color_set, &pick, id).to_string();
    let mut row = json!({"id":id,"title":p.title,"root":p.root,"origin":crate::mirror::origin_of_root(&p.root),"threadCount":count,"settledCount":settled,"updatedAt":ms(updated),"waiting":waiting,
        "icon":crate::present::badge::icon_eff(&icon_set, &pick, &p.title),"css":crate::present::badge::css_of(&color),"color":color});
    if folder_gone_cached(&p.root, nonblocking) { row["gone"] = json!(true) }
    row
}

pub(super) fn project_json_from_snap(projs: &HashMap<String, ProjectSnap>, id: &str, asks: &HashMap<String, u64>) -> Option<Value> {
    if id == crate::sidebar::SCRATCH || crate::sidebar::is_chats(id) { return None } // Conversation history (`history.list`) or Quick chats, not a project to start a thread in
    let p = projs.get(id)?;
    let stats = crate::statehost::policies()
        .and_then(|pol| pol.with_state(|st| project_stats_in_state(st, id, asks)))
        .unwrap_or_else(|| project_stats_fallback(p, id, asks));
    Some(format_project_row(id, p, stats))
}

fn project_json_from_snap_for(hub: &Hub, projs: &HashMap<String, ProjectSnap>, id: &str, asks: &HashMap<String, u64>) -> Option<Value> {
    if id == crate::sidebar::SCRATCH || crate::sidebar::is_chats(id) { return None }
    let p = projs.get(id)?;
    let stats = crate::statehost::policy_for(hub)
        .and_then(|pol| pol.with_state(|st| project_stats_in_state(st, id, asks)))
        .unwrap_or_else(|| project_stats_fallback(p, id, asks));
    Some(format_project_row(id, p, stats))
}

/// Builds all local project rows in ONE `state.read` pass and runs `origin_of_root`/`folder_gone` outside all locks.
fn build_local_project_rows(hub: &Hub, projs: &HashMap<String, ProjectSnap>, asks: &HashMap<String, u64>) -> Vec<(String, Value)> {
    build_local_project_rows_with(hub, projs, asks, false)
}

/// Like `build_local_project_rows`, with optional `nonblocking` mode that never runs synchronous
/// `reach::ask_here` / git-origin probes on the async WS worker (refreshing stale roots asynchronously).
fn build_local_project_rows_with(hub: &Hub, projs: &HashMap<String, ProjectSnap>, asks: &HashMap<String, u64>, nonblocking: bool) -> Vec<(String, Value)> {
    let ids: Vec<&String> = projs.keys().filter(|id| *id != crate::sidebar::SCRATCH && !crate::sidebar::is_chats(id)).collect();
    if ids.is_empty() { return Vec::new() }
    let all_stats: Vec<(&String, (usize, usize, u64, u64, String, String, String))> = crate::statehost::policy_for(hub)
        .and_then(|pol| pol.with_state(|st| project_stats_batch_in_state(st, &ids, asks)))
        .unwrap_or_else(|| {
            ids.iter().filter_map(|&id| projs.get(id).map(|p| (id, project_stats_fallback(p, id, asks)))).collect()
        });
    let _nb_roots = nonblocking.then(crate::mirror::NonblockingRootsGuard::enter);
    let out: Vec<(String, Value)> = all_stats.into_iter().filter_map(|(id, stats)| {
        let p = projs.get(id)?;
        Some((id.clone(), format_project_row_with(id, p, stats, nonblocking)))
    }).collect();
    if nonblocking {
        let missing = crate::mirror::missing_project_roots(
            projs.values().filter(|p| !p.root.is_empty()).map(|p| p.root.as_str()),
        );
        if !missing.is_empty() {
            crate::mirror::warm_missing_roots_async_then(missing, || {});
        } else if crate::mirror::roots_cache_due() {
            let roots: Vec<String> = projs.values().filter(|p| !p.root.is_empty()).map(|p| p.root.clone()).collect();
            if !roots.is_empty() {
                crate::mirror::warm_project_roots_async(roots);
            }
        }
    }
    out
}
const FOLDER_GONE_TTL: Duration = Duration::from_secs(10);
const FOLDER_GONE_CACHE_CAP: usize = 2048;
static FOLDER_GONE_CACHE: std::sync::LazyLock<Mutex<HashMap<String, (std::time::Instant, bool)>>> =
    std::sync::LazyLock::new(Default::default);
static FOLDER_GONE_INFLIGHT: std::sync::LazyLock<Mutex<HashSet<String>>> =
    std::sync::LazyLock::new(Default::default);
static FOLDER_GONE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
#[cfg(test)]
pub(crate) fn folder_gone_cache_clear() {
    FOLDER_GONE_CACHE.lock().unwrap().clear();
    FOLDER_GONE_INFLIGHT.lock().unwrap().clear();
    FOLDER_GONE_GEN.fetch_add(1, std::sync::atomic::Ordering::Release);
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct LocalProjRowsKey {
    store_path: std::path::PathBuf,
    local_sig: u64,
    asks_sig: u64,
    roots_gen: u64,
    folder_gone_gen: u64,
}
const LOCAL_PROJ_ROWS_CACHE_CAP: usize = 16;
static LOCAL_PROJ_ROWS_CACHE: std::sync::LazyLock<Mutex<HashMap<LocalProjRowsKey, (std::time::Instant, Arc<Vec<(String, Value)>>)>>> =
    std::sync::LazyLock::new(Default::default);
#[cfg(test)]
pub(crate) fn local_proj_rows_cache_clear() {
    LOCAL_PROJ_ROWS_CACHE.lock().unwrap().clear();
}

/// Cached `build_local_project_rows_with(hub, ..., true)` keyed by `(store_path, local_projects_signature,
/// open_ask_counts_sig, roots_cache_gen, FOLDER_GONE_GEN)`. Skips `model.read`, `capture_projects`,
/// `origin_of_root`, `folder_gone_cached`, and 90x `Value` construction on warm `far_pushes` and `projects.list`.
async fn local_project_rows_cached(hub: &Hub, precomputed_local_sig: Option<u64>) -> Arc<Vec<(String, Value)>> {
    let local_sig = precomputed_local_sig.or_else(|| local_projects_signature(hub));
    let Some(local_sig) = local_sig else {
        let projs = { let g = hub.model().await; capture_projects(&g) };
        let asks = open_ask_counts(hub);
        return Arc::new(build_local_project_rows_with(hub, &projs, &asks, true));
    };
    let key = LocalProjRowsKey {
        store_path: hub.store.path().to_path_buf(),
        local_sig,
        asks_sig: open_ask_counts_sig(hub),
        roots_gen: crate::mirror::roots_cache_gen(),
        folder_gone_gen: FOLDER_GONE_GEN.load(std::sync::atomic::Ordering::Acquire),
    };
    {
        let cache = LOCAL_PROJ_ROWS_CACHE.lock().unwrap();
        if let Some((built_at, rows)) = cache.get(&key) {
            if built_at.elapsed() < FOLDER_GONE_TTL {
                return Arc::clone(rows);
            }
        }
    }
    let projs = { let g = hub.model().await; capture_projects(&g) };
    let asks = open_ask_counts(hub);
    let rows = Arc::new(build_local_project_rows_with(hub, &projs, &asks, true));
    let mut cache = LOCAL_PROJ_ROWS_CACHE.lock().unwrap();
    if cache.len() >= LOCAL_PROJ_ROWS_CACHE_CAP && !cache.contains_key(&key) {
        cache.retain(|k, _| k.store_path != key.store_path);
        if cache.len() >= LOCAL_PROJ_ROWS_CACHE_CAP {
            cache.clear();
        }
    }
    cache.insert(key, (std::time::Instant::now(), Arc::clone(&rows)));
    rows
}

/// A project whose folder is not there any more (moved, deleted, an unplugged drive): its row says `gone`, and a phone's project page says so in red
/// under the path, as the desktop's page does. Cached briefly (10s) so `projects.list`, `sections::page`, and `far_pushes` avoid synchronous `Path::is_dir()` syscalls.
pub(crate) fn folder_gone(root: &str) -> bool {
    folder_gone_cached(root, false)
}

/// Like `folder_gone`, but when `nonblocking` is true (e.g. under `state.read`), never runs synchronous `Path::is_dir()`
/// on stale or cold-miss entries: returns the cached value (or `false` on cold miss) and refreshes asynchronously.
pub(crate) fn folder_gone_cached(root: &str, nonblocking: bool) -> bool {
    if root.is_empty() { return false }
    let now = std::time::Instant::now();
    let stale_val = {
        let cache = FOLDER_GONE_CACHE.lock().unwrap();
        if let Some(&(at, gone)) = cache.get(root) {
            if now.saturating_duration_since(at) < FOLDER_GONE_TTL {
                return gone;
            }
            Some(gone)
        } else {
            None
        }
    };
    if nonblocking {
        if FOLDER_GONE_INFLIGHT.lock().unwrap().insert(root.to_string()) {
            let r = root.to_string();
            let work = move || {
                if let Ok(there) = crate::files::reach::ask_here(&r, crate::files::reach::GLANCE) {
                    let gone = !there;
                    let ts = std::time::Instant::now();
                    let mut cache = FOLDER_GONE_CACHE.lock().unwrap();
                    if cache.len() >= FOLDER_GONE_CACHE_CAP && !cache.contains_key(&r) {
                        cache.clear();
                    }
                    let changed = cache.insert(r.clone(), (ts, gone)).map_or(gone, |(_, prev)| prev != gone);
                    if changed {
                        FOLDER_GONE_GEN.fetch_add(1, std::sync::atomic::Ordering::Release);
                    }
                }
                FOLDER_GONE_INFLIGHT.lock().unwrap().remove(&r);
            };
            if let Ok(h) = tokio::runtime::Handle::try_current() {
                h.spawn_blocking(work);
            } else {
                std::thread::spawn(work);
            }
        }
        return stale_val.unwrap_or(false);
    }
    // a folder that does not answer (its drive is gone) keeps what was last known of it: the list of projects, and with it a phone's or the web page's whole line, does not wait for it
    let gone = match crate::files::reach::ask_here(root, crate::files::reach::GLANCE) { Ok(there) => !there, Err(_) => return stale_val.unwrap_or(false) };
    let mut cache = FOLDER_GONE_CACHE.lock().unwrap();
    if cache.len() >= FOLDER_GONE_CACHE_CAP && !cache.contains_key(root) {
        cache.clear();
    }
    let changed = cache.insert(root.to_string(), (now, gone)).map_or(gone, |(_, prev)| prev != gone);
    if changed {
        FOLDER_GONE_GEN.fetch_add(1, std::sync::atomic::Ordering::Release);
    }
    gone
}

/// The linked machines' projects and threads next to this hub's: `f(shown machines, unified marks and join map, the pick)` (docs/PHONE-DATA.md, Your machines).
pub(super) fn with_far<R>(hub: &Hub, want: &str, f: impl FnOnce(&machines::Far, &crate::present::screen::Unified, &str) -> R) -> R {
    let m = hub.mirrors(); let here = m.here();
    m.shown(|far| {
        let pick = machines::pick_of(want, far);
        // the join stays whatever is picked: a machine picked filters the merged rows (machines::pick_rows), it never splits them
        let join = crate::statehost::policy_for(hub)
            .and_then(|p| p.with_state(|st| crate::present::screen::join_full_cached(st, far, m)))
            .unwrap_or_else(|| Arc::new(crate::present::merged::Join { far: HashMap::new(), rows: HashMap::new() }));
        let marks = m.marks(far.iter().map(|(n, _)| n.as_str()).chain([here.as_str()]));
        let res = f(far, &crate::present::screen::Unified { far: &join.far, marks: &marks, here: &here, rows: &join.rows }, &pick);
        crate::present::screen::drop_arc_off_thread(Some(join));
        res
    })
}
/// The merged project rows from pre-built local rows (zero `state.read` and zero `is_dir()` under `mirrors.shown`).
fn merged_rows_from_local(local_rows: &[(String, Value)], far: &machines::Far, un: &crate::present::screen::Unified) -> Vec<(u64, String, Value)> {
    let far_stats = machines::far_stats_by_machine(far, "");
    let ps = machines::partners_with_stats(&far_stats, un.far);
    let mut items: Vec<(u64, String, Value)> = local_rows.iter().map(|(i, v)| {
        let mut v = v.clone();
        if let Some(x) = ps.get(i) { machines::join_project(&mut v, x, un) }
        (v["updatedAt"].as_u64().unwrap_or(0), i.clone(), v)
    }).collect();
    items.extend(machines::project_rows_with_stats(&far_stats, un.far, un).into_iter().map(|(a, i, mut v)| { if let Some(x) = ps.get(&i) { machines::join_project(&mut v, x, un) } (a, i, v) }));
    items.extend(machines::off_rows(un));
    for it in items.iter_mut() { machines::merged_fields(&mut it.2, un); }
    items
}
/// The merged project rows (projects.list, and what is pushed when one moves): one row per project key over every machine (present/merged.rs):
/// this hub's copy, else a linked machine's, holds the others' counts; `key`, `machines` (chips), `default` (where new work runs) on each.
#[cfg(test)]
fn merged_rows(hub: &Hub, projs: &HashMap<String, ProjectSnap>, asks: &HashMap<String, u64>, far: &machines::Far, un: &crate::present::screen::Unified) -> Vec<(u64, String, Value)> {
    let local_rows = build_local_project_rows(hub, projs, asks);
    merged_rows_from_local(&local_rows, far, un)
}
/// One merged project row by its id ("" pick), for a push: computes only the requested project instead of all projects.
fn merged_row(hub: &Hub, projs: &HashMap<String, ProjectSnap>, asks: &HashMap<String, u64>, id: &str) -> Option<Value> {
    if id.starts_with("@off:") {
        return with_far(hub, "", |_, un, _| {
            let mut v = machines::off_row(un, id)?;
            machines::merged_fields(&mut v, un);
            Some(v)
        });
    }
    if projs.contains_key(id) {
        let mut row = project_json_from_snap_for(hub, projs, id, asks)?;
        return with_far(hub, "", |far, un, _| {
            let ps = machines::partners_for(far, "", un.far, id);
            if !ps.is_empty() { machines::join_project(&mut row, &ps, un); }
            machines::merged_fields(&mut row, un);
            Some(row)
        });
    }
    with_far(hub, "", |far, un, _| {
        let mut row = machines::project_row_for(far, "", un.far, un, id)?;
        let ps = machines::partners_for(far, "", un.far, id);
        if !ps.is_empty() { machines::join_project(&mut row, &ps, un); }
        machines::merged_fields(&mut row, un);
        Some(row)
    })
}
/// Builds a batch of local and far thread rows from pre-captured `ThreadSnap`s without holding `model.read`.
pub(super) fn thread_rows_batch_from_snaps(hub: &Hub, snaps: &HashMap<String, ThreadSnap>, ids: &[String], asks: &HashMap<String, u64>, join: &HashMap<String, String>) -> HashMap<String, Value> {
    let mut local_ids: Vec<String> = Vec::new();
    let mut far_ids: Vec<String> = Vec::new();
    for id in ids {
        if snaps.contains_key(id) {
            local_ids.push(id.clone());
        } else if id.contains('~') {
            far_ids.push(id.clone());
        }
    }
    let batch = ThreadRowBatch::build(hub, &local_ids);
    let mut out = HashMap::with_capacity(ids.len());
    for id in &local_ids {
        if let Some(snap) = snaps.get(id) {
            out.insert(id.clone(), thread_json_batched_from_snap(hub, id, snap, asks, &batch));
        }
    }
    if !far_ids.is_empty() {
        let far = hub.far();
        let previews: HashMap<String, String> = far_ids.iter().map(|id| {
            let p = far.as_ref().and_then(|f| f.page(id, 0, 8))
                .and_then(|pg| pg.rows.iter().filter(|r| r.thread == *id).find(|r| r.kind == "msg" && !r.text.trim().is_empty()).map(message_preview))
                .unwrap_or_default();
            (id.clone(), p)
        }).collect();
        hub.mirrors().shown(|fars| {
            for id in &far_ids {
                let Some((mname, st)) = machines::holder(fars, id) else { continue };
                let Some(t) = st.threads.get(id) else { continue };
                let preview = previews.get(id).map(String::as_str).unwrap_or("");
                if let Some(v) = machines::thread_json(id, st, &machines::project_shown(&t.project, join), &hub.mirrors().mark(mname), preview) {
                    out.insert(id.clone(), v);
                }
            }
        });
    }
    out
}
/// A thread row of this hub or of a linked machine (`<link>~<id>`, built from its mirror: no log to read, so its preview is the mirror's last words).
pub(super) fn thread_row_from_snap(hub: &Hub, snap: Option<&ThreadSnap>, id: &str, asks: &HashMap<String, u64>, join: &HashMap<String, String>) -> Option<Value> {
    if let Some(s) = snap { return Some(thread_json_from_snap(hub, id, s, asks)) }
    if !id.contains('~') { return None }
    let far = hub.far();
    let preview = far.as_ref().and_then(|f| f.page(id, 0, 8)).and_then(|pg| pg.rows.iter().filter(|r| r.thread == id).find(|r| r.kind == "msg" && !r.text.trim().is_empty()).map(message_preview)).unwrap_or_default();
    hub.mirrors().shown(|fars| { let (mname, st) = machines::holder(fars, id)?; let t = st.threads.get(id)?;
        machines::thread_json(id, st, &machines::project_shown(&t.project, join), &hub.mirrors().mark(mname), &preview) })
}
/// A thread just made on a linked machine: from its mirror when that has it already, else what is known (the mirror catches up and the phone's list pushes it again).
pub(super) fn far_made_from_snap(hub: &Hub, snap: Option<&ThreadSnap>, id: &str, project: &str, title: &str) -> Value {
    if let Some(t) = thread_row_from_snap(hub, snap, id, &HashMap::new(), &HashMap::new()) { return t }
    let mark = hub.mirrors().shown(|far| far.iter().find(|(_, st)| st.projects.contains_key(project)).map(|(n, _)| hub.mirrors().mark(n))).unwrap_or_else(|| json!(null));
    json!({"id":id,"project":project,"title":title,"state":"idle","updatedAt":now_ms(),"pinned":false,"settled":false,"settledAt":0,"archived":false,"provider":"","model":"","effort":"","runtime":"","chip":"","preview":"","waiting":0,"status":"","parent":"","history":false,"mark":mark})
}
/// A cursor is "<updatedAt>:<id>" over a list sorted newest first, ties by id.
fn page_of(mut items: Vec<(u64, String, Value)>, limit: usize, before: &str) -> (Vec<Value>, Value) {
    items.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    if let Some((a, i)) = before.split_once(':') { if let Ok(a) = a.parse::<u64>() { items.retain(|x| x.0 < a || (x.0 == a && x.1.as_str() > i)) } }
    let more = items.len() > limit; items.truncate(limit);
    let next = if more { items.last().map(|x| json!(format!("{}:{}", x.0, x.1))).unwrap_or(Value::Null) } else { Value::Null };
    (items.into_iter().map(|x| x.2).collect(), next)
}
fn limit_of(p: &Value, dflt: usize, max: usize) -> usize { p.get("limit").and_then(Value::as_u64).map_or(dflt, |n| (n as usize).clamp(1, max)) }
/// Keep the top `lim` `(ts, id)` entries ordered by `b.0.cmp(&a.0).then(a.1.cmp(&b.1))`
/// in O(N + lim log lim) via `select_nth_unstable_by` instead of sorting all N entries.
/// Returns `true` when more than `lim` entries existed.
pub(crate) fn select_top_k_threads(keyed: &mut Vec<(u64, String)>, lim: usize) -> bool {
    let more = keyed.len() > lim;
    if lim == 0 {
        keyed.clear();
        return more;
    }
    let cmp = |a: &(u64, String), b: &(u64, String)| b.0.cmp(&a.0).then(a.1.cmp(&b.1));
    if keyed.len() > lim {
        keyed.select_nth_unstable_by(lim, cmp);
        keyed.truncate(lim);
    }
    keyed.sort_unstable_by(cmp);
    more
}

/// The buttons of an ask, in the desktop's words (present/thread.rs asks_json): the files' approval of a buy thread is Send or Not now, a settings proposal Approve or Reject.
fn ask_options(kind: &str, tool: &str, options: &str) -> Value {
    if kind == "plan" { return json!([{"id":"implement","label":"Implement"},{"id":"dismiss","label":"Dismiss"}]) }
    if kind == "approval" { return match tool {
        "order_quote" => json!([{"id":"accept","label":"Send"},{"id":"decline","label":"Not now"}]),
        "settings_proposal" => json!([{"id":"accept","label":"Approve"},{"id":"decline","label":"Reject"}]),
        _ => json!([{"id":"accept","label":"Allow"},{"id":"session","label":"Allow for this session"},{"id":"decline","label":"Decline"}]) } }
    if let Some(spec) = crate::agents::ask::parse_stored(options) {
        return Value::Array(spec.choices.into_iter().map(|c| {
            let mut o = json!({"id": c.label, "label": c.label});
            if !c.description.is_empty() { o["description"] = json!(c.description); }
            o
        }).collect());
    }
    let labels: Vec<String> = match serde_json::from_str::<Value>(options) {
        Ok(Value::Array(xs)) => xs.iter().filter_map(|x| x.as_str().map(str::to_string).or_else(|| x["label"].as_str().map(str::to_string))).collect(),
        _ => options.split(|c| c == '\n' || c == '|').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
    };
    Value::Array(labels.into_iter().map(|l| json!({"id":l,"label":l})).collect())
}
fn ask_entry(e: &Value, answered: Option<&str>) -> Value {
    let (kind, tool, detail) = (s(e, "kind"), s(e, "tool"), s(e, "detail"));
    // the list of what would be ordered (settings/order.rs PICK_TOOL): on the phones the items in the question and a typed answer ("all", or what to
    // leave out or add); the hub writes the answer as the order list the desktop's ticks make
    let pick = tool == crate::settings::order::PICK_TOOL;
    let spec = if kind == "input" { crate::agents::ask::parse_stored(s(e, "options")) } else { None };
    let q = if pick { format!("{detail}\n{}\n{}", s(e, "options").lines().filter(|l| !l.trim().is_empty()).map(|l| format!("\u{2022} {}", l.trim())).collect::<Vec<_>>().join("\n"), crate::settings::order::PICK_PHONE_HINT) }
        else if kind == "browser" && tool == "task_pause" {
            serde_json::from_str::<Value>(detail).ok()
                .and_then(|v| v["question"].as_str().filter(|q| !q.is_empty()).map(str::to_owned))
                .unwrap_or_else(|| "Browser".into())
        }
        else if kind == "approval" && tool == "order_quote" { format!("Send these files for a quote?\n{detail}") }
        // the proposal says itself what it is (settings/proposal.rs `detail`): a client without its card shows these words
        else if kind == "approval" && tool == crate::settings::proposal::TOOL && !detail.is_empty() { detail.to_string() }
        else if kind == "approval" { if detail.is_empty() { tool.to_string() } else { format!("{tool}: {detail}") } } else { detail.to_string() };
    let oauth_server = tool.strip_prefix("mcp_oauth:");
    let head = if oauth_server.is_some() {
        json!("Sign in required")
    } else if kind == "plan" {
        json!("Proposed plan")
    } else if let Some(ref sp) = spec {
        if sp.header.is_empty() { json!("The agent asks") } else { json!(format!("The agent asks · {}", sp.header)) }
    } else if kind == "input" {
        json!("The agent asks")
    } else {
        Value::Null
    };
    let mut opts = if pick { json!([]) } else { ask_options(kind, tool, s(e, "options")) };
    if oauth_server.is_some() {
        if let Some(arr) = opts.as_array_mut() {
            if let Some(first) = arr.first_mut().and_then(Value::as_object_mut) {
                first.insert("primary".into(), json!(true));
                first.insert("authAction".into(), json!("mcp-oauth-start"));
            }
        }
    }
    let mut ask = json!({"id":s(e,"id"),"kind":kind,"head":head,"state":if answered.is_some() {"answered"} else {"open"},"question":q,"options":opts});
    if let Some(sid) = oauth_server {
        ask["authAction"] = json!("mcp-oauth-start");
        ask["authServer"] = json!(sid);
        ask["allowOther"] = json!(false);
    } else if kind == "plan" {
        ask["revise"] = json!(true);
    } else if let Some(sp) = spec {
        if sp.multi { ask["multi"] = json!(true); }
        ask["allowOther"] = json!(sp.other);
    } else if kind == "input" && !pick {
        ask["allowOther"] = json!(true);
    }
    if let Some(a) = answered { ask["answered"] = json!(a) }
    json!({"id":format!("ask:{}",s(e,"id")),"kind":"ask","text":q,"at":ms(e["at"].as_u64().unwrap_or(0)),"ask":ask})
}
async fn ask_entry_for(hub: &Hub, e: &Value, answered: Option<&str>) -> Value {
    let mut entry = ask_entry(e, answered);
    if answered.is_none() && s(e, "tool") == crate::settings::proposal::TOOL {
        let th = s(e, "thread");
        let from = { hub.model().await.threads.get(th).map(|t| t.title.clone()).unwrap_or_default() };
        let opts = s(e, "options");
        let named = crate::settings::proposal::Proposal::of_options(opts);
        let now = crate::settings::proposal::Snapshot::log(hub, &named.keys()).await;
        if let Some(p) = crate::settings::proposal::card_of(opts, &from, &|k| now.now(k)) {
            entry["ask"]["proposal"] = p;
            entry["ask"]["head"] = json!("Suggested settings");
        }
    }
    entry
}
async fn open_asks_for(hub: &Hub, thread: &str) -> Vec<Value> {
    let raw: Vec<Value> = open_ask_index(hub).into_iter().filter(|(_, t, _)| t == thread).filter_map(|(_, _, at)| hub.store.get(at).ok()).filter_map(|l| serde_json::from_str::<Value>(&l).ok()).collect();
    let mut out = Vec::with_capacity(raw.len());
    for e in raw { out.push(ask_entry_for(hub, &e, None).await); }
    out
}
/// A close names only the ask. Its opening line may be arbitrarily far back.
fn ask_opened(hub: &Hub, id: &str) -> Option<Value> {
    let mut end = hub.store.len();
    while end > 0 {
        let from = end.saturating_sub(ASK_SCAN);
        let lines = hub.store.range(from, end).ok()?;
        if let Some(e) = lines.iter().rev().filter(|l| l.contains("\"AskOpened\"") && l.contains(id))
            .filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|e| s(e, "id") == id) {
            return Some(e)
        }
        end = from;
    }
    None
}
// Keep wire order and move the already-built page into the response. json!
// would serialize each interpolated value back into a fresh Value.
fn entries_response(thread: Value, out: Vec<Value>, next: Value) -> Value {
    let mut page = serde_json::Map::with_capacity(3);
    page.insert("thread".into(), thread);
    page.insert("entries".into(), Value::Array(out));
    page.insert("next".into(), next);
    Value::Object(page)
}

fn far_entries(hub: &Hub, f: &Arc<dyn crate::api::FarView>, th: &str, p: &Value, bot: bool) -> Result<Value, Value> {
    let before: u64 = s(p, "before").parse().unwrap_or(0);
    // The mirror caches display pages for the desktop, which may include
    // extra drawer children. The raw data/1 cursor still counts each entry.
    let limit = limit_of(p, 32, 32);
    let page = f.page(th, before, limit).ok_or_else(|| err("unknown thread"))?;
    let ids: HashSet<u64> = page.ids.iter().take(limit).copied().collect();
    let mut rows: Vec<&crate::model::Row> = page.rows.iter().filter(|r| ids.contains(&r.ord) && r.thread == th).collect();
    rows.sort_by_key(|r| r.ord);
    let backend = if bot { backend_of(th, &page.rows, far_older(f, th, &page.rows)) } else { HashSet::new() };
    let mut noise = crate::present::thread::Noise::default();
    let models_cat = std::cell::OnceCell::new();
    let mut out: Vec<Value> = rows.iter().filter(|r| noise.shown(r.kind == "msg", &r.role, &r.akind, &r.text)).filter_map(|r| row_entry_hid_with(r, bot, &backend, &models_cat)).collect();
    enrich_replies_far(hub, th, &mut out);
    enrich_launched_far(hub, th, &mut out);
    let more = page.below > 0 || page.rows.iter().map(|r| r.ord).collect::<HashSet<_>>().len() > ids.len();
    // (the oldest the page read, shown or not: what this thread sent into another takes a place on it too)
    let next = if more { ids.iter().min().map(|o| json!(o.to_string())).unwrap_or(Value::Null) } else { Value::Null };
    let title = rows.iter().find(|r| r.kind == "msg" && r.role == "user").map(|r| clip(&shown_text(&r.text), 60)).unwrap_or_default();
    let thread = json!({"id":th,"project":"","title":title,"state":"idle","updatedAt":rows.last().map_or(0, |r| ms(r.at)),"pinned":false,"settled":false,"settledAt":0,"archived":false,"provider":"","model":"","effort":"","runtime":"","chip":"","preview":"","waiting":0,"parent":"","history":false});
    Ok(entries_response(thread, out, next))
}
/// The rows of a mirrored bot's conversation before a page, back to the input its turn began with
fn far_older(f: &Arc<dyn crate::api::FarView>, th: &str, page: &[crate::model::Row]) -> Vec<crate::model::Row> {
    let Some(from) = oldest_ent(page).filter(|e| e.ord > 1) else { return vec![] };
    crate::present::thread::back_to_input(th, from, |e| f.page(th, e.ord as u64, 32).map(|p| p.rows).unwrap_or_default())
}
fn oldest_ent(rows: &[crate::model::Row]) -> Option<crate::model::Ent> { rows.iter().min_by_key(|r| r.ord).map(|r| crate::model::Ent { seq: r.seq as u32, ord: r.ord as u32 }) }
/// Bot.backend over a page: its rows oldest first, and `older` (the rows before it, any order) for the turn the first one was written in.
fn backend_of(thread: &str, rows: &[crate::model::Row], older: Vec<crate::model::Row>) -> HashSet<String> {
    let mut old = older; old.retain(|r| r.thread == thread); old.sort_by(|a, b| b.seq.cmp(&a.seq));
    backend_from(thread, rows, crate::present::thread::turn_of(&old))
}
fn backend_from(thread: &str, rows: &[crate::model::Row], before: crate::present::thread::Turnk) -> HashSet<String> {
    let mut rs: Vec<&crate::model::Row> = rows.iter().filter(|r| r.thread == thread).collect(); rs.sort_by_key(|r| r.seq);
    crate::present::thread::backend_replies(rs.into_iter().map(crate::present::thread::turn_row), before)
}
/// The backend replies on the newest page of a local thread (what its chat leaves out: `present::thread::backend_replies`)
#[cfg(test)]
pub async fn backend_now(hub: &Hub, th: &str) -> HashSet<String> {
    let ents_snap = { let m = hub.model().await; m.data_snap(th, 0) };
    let resolved = ents_snap.resolve();
    let picks = resolved.page_picks(0, 32);
    let older_picks = picks.picks.iter().min_by_key(|e| e.ord).copied().filter(|e| e.ord > 1).map(|oldest| resolved.page_picks_before_ent(oldest, 32));
    let Ok(page) = crate::model::Model::hydrate_page(&hub.store, picks) else { return HashSet::new() };
    let older = older_picks.and_then(|op| crate::model::Model::hydrate_page(&hub.store, op).ok()).map(|p| p.rows).unwrap_or_default();
    backend_of(th, &page.rows, older)
}
/// Whether `thread` is a bot's conversation (the uberbot's chat among them), from the hub's state; false before the state is up
pub fn bot_chat(thread: &str) -> bool { #[cfg(test)] if tests::BOTS.lock().unwrap().contains(thread) { return true } crate::statehost::policies().and_then(|p| p.with_state(|st| st.bot_threads_has(thread))).unwrap_or(false) }
/// a linked machine's thread is a bot's conversation there (its mirror's state says)
pub(crate) fn far_bot(hub: &Hub, th: &str) -> bool { hub.mirrors().shown(|far| machines::holder(far, th).map_or(false, |(_, st)| st.bot_threads_has(th))) }
/// A person's message on a page, in a push and in the send result. Split one whole leading block
/// before hiding attachment lines (the quote length counts them) and resolving references in the body.
fn user_entry(id: &str, text: &str, at: u64) -> Value {
    let reply = crate::bots::reply::of(text);
    let body = reply.as_ref().map_or(text, |(_, _, body)| body.as_str());
    let mut en = json!({"id":id,"kind":"user","text":shown_text(body),"at":at});
    if let Some((to, quote, _)) = reply {
        en["replyTo"] = json!({"id":to,"quote":quote.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("")});
    }
    en
}
/// `bot`: the thread is a bot's conversation (`present::thread::bot_private`)
fn row_entry(r: &crate::model::Row, bot: bool) -> Option<Value> { row_entry_hid(r, bot, &HashSet::new()) }
/// `backend`: the replies of turns that were not the person's (`present::thread::backend_replies`), agentOnly in a bot's conversation too
fn row_entry_hid(r: &crate::model::Row, bot: bool, backend: &HashSet<String>) -> Option<Value> {
    row_entry_hid_with(r, bot, backend, &std::cell::OnceCell::new())
}
/// `backend`: the replies of turns that were not the person's (`present::thread::backend_replies`), agentOnly in a bot's conversation too
fn row_entry_hid_with(r: &crate::model::Row, bot: bool, backend: &HashSet<String>, catalog: &std::cell::OnceCell<Value>) -> Option<Value> {
    let at = ms(r.at);
    if r.kind == "msg" {
        if let Some(inc) = crate::present::thread::incoming_info(&r.id, &r.role, &r.text) {
            let mut en = json!({"id":r.id,"kind":"note","label":inc.mobile_label(),"tone":inc.tone,"text":crate::settings::order::pay_shown(&inc.body),"at":at});
            // the person's code review is a card with its heading ("Code review · 2 comments on 1 file"): a client that draws notes bare shows the label over it
            if inc.category == "review" { en["card"] = json!("review") }
            if crate::present::thread::hidden(bot, &r.id, &r.role, &r.text) || (bot && backend.contains(&r.id)) { en["agentOnly"] = json!(true) }
            return Some(en);
        }
        let kind = match r.role.as_str() { "user" => "user", "assistant" => "assistant", _ => "note" };
        if kind == "assistant" && r.text.trim().is_empty() { return None }
        let mut en = if kind == "user" { user_entry(&r.id, &r.text, at) }
            else { json!({"id":r.id,"kind":kind,"text":crate::settings::order::pay_shown(&r.text),"at":at}) };
        if let Some(v) = r.akind.strip_prefix("voice").and_then(|j| serde_json::from_str::<Value>(j).ok()) { en["voice"] = v }
        if kind == "user" {
            with_refs_catalog(&mut en, catalog); with_skill_refs(&mut en, &r.thread);
            with_attached(&mut en, &r.text);
        }
        if crate::present::thread::hidden(bot, &r.id, &r.role, &r.text) || (bot && backend.contains(&r.id)) { en["agentOnly"] = json!(true) }
        crate::present::reflabel::with_links(&mut en, &r.thread, &mut Default::default());
        if kind == "assistant" {
            with_images(&mut en, &r.text, &r.thread); with_files(&mut en, &r.text, &r.thread); with_copy(&mut en);
            if let Some(mut p) = crate::present::mailpush::card(&r.id, &r.akind, &r.text, r.at) {
                let acked = crate::statehost::policies().and_then(|pol| pol.with_state(|st| {
                    let all_at: u64 = st.settings.get(&crate::present::mailpush::ack_all_key(&r.thread)).and_then(|v| v.parse().ok()).unwrap_or(0);
                    let one = st.settings.get(&crate::present::mailpush::ack_key(&r.id)).is_some_and(|v| !v.is_empty() && v != "0");
                    crate::present::mailpush::is_acked(r.at, all_at, one)
                })).unwrap_or(false);
                if let Some(o) = p.as_object_mut() { o.insert("acked".into(), json!(acked)); }
                en["push"] = p;
            }
        }
        return Some(en);
    }
    act_entry(&r.thread, &r.id, &r.role, &r.akind, if bot { crate::present::thread::steer_said(&r.role, &r.akind, &r.text) } else { &r.text }, at)
}
/// An activity as the phones see it, in the desktop's words (present/thread.rs): a tool call by its shown name, a design step by what changed, anything else a note
/// with its name and tone. A phone folds a run of `tool` and `step` entries (docs/PHONE-DATA.md); the design as it was before an edit is no entry at all.
fn act_entry(thread: &str, id: &str, role: &str, akind: &str, text: &str, at: u64) -> Option<Value> {
    use crate::present::thread as pt;
    if crate::files::kicad::review::in_card(role, akind, text) { return None } // the review's card says it (present/thread.rs)
    let e = pt::Ent { id: id.into(), msg: false, role: role.into(), akind: akind.into(), text: text.into(), at };
    Some(match role {
        // a `/give` handoff received: its card (docs/PHONE-DATA.md, "Handoffs")
        h if h == crate::present::thread::HANDOFF_TONE && crate::present::thread::handoff_card(text).is_some() => { let c = crate::present::thread::handoff_card(text).unwrap_or_default(); json!({"id":id,"kind":"handoff","text":c["summary"],"handoff":c,"at":at}) }
        "tool" => { let mut v = json!({"id":id,"kind":"tool","text":text,"at":at,"tool":{"name":pt::shown_name(akind),"summary":if text == akind { String::new() } else { clip(text, 200) },"state":"done"}});
            // an Agent or Task call names the subagent it started: `thread.sub {thread, key: sub}` opens its view
            let sub = crate::present::panels::sub_key(akind, id); if !sub.is_empty() { v["tool"]["sub"] = json!(sub) } v }
        // a chat terminal: a card the phone draws and streams (data/term.rs)
        r if r == crate::term::emb::TONE && akind == crate::term::emb::KIND => term::entry(thread, id, text, at),
        "step" if pt::step_base(&e) => return None,
        "step" => json!({"id":id,"kind":"step","text":text,"label":pt::step_row(&e),"at":at}),
        _ => { let mut a = pt::plain_act(&e);
            // a turn the restart cut, carrying on: when, on the person's clock (docs/PHONE-DATA.md, Restarts)
            if pt::restart_note(&e) { let now = now_ms() / 1000; let c = crate::statehost::policies().and_then(|p| p.with_state(|st| pt::person_zone(st).map(|z| pt::clock(at / 1000, now, &z)))).flatten().unwrap_or_default(); a["text"] = json!(pt::carry_row(&c)) }
            let mut n = json!({"id":id,"kind":"note","text":a["text"],"label":a["label"],"tone":a["tone"],"at":at}); if a.get("copy").is_some() { n["copy"] = a["copy"].clone() }
            // a thought: the phone draws it folded to its first line and opens it with a tap (docs/PHONE-DATA.md, Fold)
            if a["folds"] == true { n["folds"] = json!(true) } n }
    })
}
/// Resolved `&provider/model` references in a user entry's shown text (same shape as `present::thread`: `{word, kind, id, label}`).
fn with_refs_with(en: &mut Value, models_json: Option<&str>) {
    let text = en["text"].as_str().unwrap_or("");
    if !text.contains('&') { return }
    let refs = match models_json {
        Some(raw) => crate::session::composer::mention::model_refs_in_with(text, raw),
        None => crate::session::composer::mention::model_refs_in(text),
    };
    if !refs.is_empty() { en["refs"] = Value::Array(refs); }
}

fn with_refs_catalog(en: &mut Value, catalog: &std::cell::OnceCell<Value>) {
    let text = en["text"].as_str().unwrap_or("");
    if !text.contains('&') { return }
    let all = catalog.get_or_init(crate::session::composer::mention::models_catalog);
    let refs = crate::session::composer::mention::model_refs_in_catalog(text, all);
    if !refs.is_empty() { en["refs"] = Value::Array(refs); }
}

fn with_refs(en: &mut Value) { with_refs_with(en, None); }

/// A thread's skills for the `$skill` words of its messages and its draft (session/mention.rs `skill_scope`), kept two seconds: a page of messages asks once.
/// The state is read under its lock; the skill folders after it.
pub(crate) fn skill_scope_of(thread: &str) -> Option<std::sync::Arc<crate::session::composer::mention::SkillScope>> {
    use crate::session::composer::mention as m; use std::sync::{Arc, Mutex, OnceLock}; use std::time::{Duration, Instant};
    static MEMO: OnceLock<Mutex<HashMap<String, (Instant, Arc<m::SkillScope>)>>> = OnceLock::new();
    let memo = MEMO.get_or_init(Default::default);
    if let Some((at, s)) = memo.lock().unwrap().get(thread) { if at.elapsed() < Duration::from_secs(2) { return Some(s.clone()) } }
    let facts = crate::statehost::policies()?.with_state(|st| m::skill_facts(st, thread))?;
    let scope = Arc::new(m::skill_scope_of(facts));
    let mut g = memo.lock().unwrap(); if g.len() > 64 { g.clear() } g.insert(thread.to_string(), (Instant::now(), scope.clone()));
    Some(scope)
}
/// The other reference words of a user entry's shown text, after its model references: its bots, threads, projects, rooms and machines (session/mention.rs
/// `refs_plain`, with the ids the phones know) and its `$skill` words (feature `skillrefs`). The clients draw a pill in each word's place (docs/PHONE-DATA.md, Pills).
fn with_skill_refs(en: &mut Value, thread: &str) {
    use crate::session::composer::mention as m;
    let text = en["text"].as_str().unwrap_or("");
    let mut refs: Vec<Value> = vec![];
    if m::has_ref_word(text) { refs.extend(crate::statehost::policies().and_then(|p| p.with_state(|st| m::refs_plain(st, text))).unwrap_or_default().into_iter().filter(|r| r["kind"] != "model")); }
    if m::has_skill_word(text) { if let Some(scope) = skill_scope_of(thread) { refs.extend(m::skill_refs(&scope, text)); } }
    if refs.is_empty() { return }
    match en.get_mut("refs").and_then(Value::as_array_mut) { Some(a) => a.extend(refs), None => en["refs"] = Value::Array(refs) }
}

/// What of a message there is to copy (feature `copy`, md/copy.rs `spans`): `copy: [{text, cmd}]`, each fenced block and each inline code span with a
/// kind, in order; left out when there is none. A phone that draws the Markdown itself gives a span a copy button when its text is listed.
pub(crate) fn with_copy(en: &mut Value) {
    let text = en["text"].as_str().unwrap_or("");
    if !text.contains('`') { return }
    let key = crate::present::thread::Blocks::key(text);
    static COPY_CACHE: std::sync::LazyLock<Mutex<crate::present::thread::Blocks>> =
        std::sync::LazyLock::new(Default::default);
    let hit = COPY_CACHE.lock().unwrap().get(key);
    let spans = hit.unwrap_or_else(|| {
        let spans = crate::md::copy::spans(text);
        COPY_CACHE.lock().unwrap().put(key, text.len(), &spans);
        spans
    });
    if !spans.is_empty() { en["copy"] = Value::Array(spans); }
}
/// The paths of attached images are told to the agent in the message's text (`[attachment: <path>]` lines, the ones agents/inputs.rs reads as image
/// blocks; messages from before said `[Attached image: <path>]`, which the agent got as words only); the phone shows the pictures instead.
/// File chips in display order. Search needs just the names, without constructing the wire objects.
pub(crate) fn file_chips(t: &str) -> impl Iterator<Item = (&str, &str)> {
    let text = if t.contains("[attachment: ") { t } else { "" };
    text.lines().filter_map(|line| {
        let path = line.trim().strip_prefix("[attachment: ")?.strip_suffix(']')?;
        if path.is_empty() || !crate::agents::inputs::mime(path).is_empty() { return None }
        let mut parts = path.rsplit(['/', '\\']);
        let base = parts.next().unwrap_or(path);
        let name = if parts.any(|part| part == "attachments") { base.split_once('-').map_or(base, |(_, n)| n) } else { base };
        Some((if name.is_empty() { base } else { name }, path))
    })
}
/// The files (not pictures: those come as `attachments`) a person's message carries as `[attachment: <path>]` lines (a phone's or the desktop's
/// `POST /attach`, then the line in the text), as `attached: [{name, path}]`: the text a phone shows drops the lines, so it draws these as chips.
/// `name` is the file's own name: an upload is stored as `<key>-<name>` in the hub's attachments folder, the key is dropped.
pub(crate) fn attached_files(t: &str) -> Vec<Value> {
    file_chips(t).map(|(name, path)| json!({"name":name,"path":path})).collect()
}
fn with_attached(en: &mut Value, raw: &str) { let a = attached_files(raw); if !a.is_empty() { en["attached"] = json!(a) } }
/// Pages and live updates share the same per-item lookup as desktop.
fn push_projects(hub: &Hub, entries: &mut [Value]) {
    if !entries.iter().any(|e| e.get("push").is_some()) { return }
    hub.mirrors().shown(|far| {
        crate::statehost::with_state_of(hub, |local| {
            let joined_arc = if far.is_empty() { None } else { Some(crate::present::screen::join_full_cached(local, far, hub.mirrors())) };
            let empty = HashMap::new();
            let joined = joined_arc.as_ref().map_or(&empty, |j| &j.far);
            let projects = crate::present::mailpush::Projects { local, far, joined };
            for push in entries.iter_mut().filter_map(|e| e.get_mut("push")) {
                projects.enrich(push, |_| {});
            }
        });
    });
}

/// Pages one answer holds at most when it reads back to a message.
const PAGES_BACK: usize = 32;
/// `thread.entries {before, until}`: the pages before the cursor up to the one that holds the message `until`, as one, so a client that goes to a message
/// far back does not ask once for every 32 rows. Not there after `PAGES_BACK` pages: these, and the client goes on from `next`.
async fn entries_back(hub: &Hub, p: &Value) -> Result<Value, Value> {
    let mut page = entries(hub, p).await?;
    let until = s(p, "until");
    if until.is_empty() || s(p, "before").is_empty() { return Ok(page) }
    let rows = |page: &mut Value| page["entries"].as_array_mut().map(std::mem::take).unwrap_or_default();
    let mut read = vec![rows(&mut page)];
    while read.len() < PAGES_BACK && !read[read.len() - 1].iter().any(|e| e["id"] == until) {
        let Some(next) = page["next"].as_str() else { break };
        let mut q = p.clone(); q["before"] = json!(next);
        page = entries(hub, &q).await?;
        read.push(rows(&mut page));
    }
    page["entries"] = json!(read.into_iter().rev().flatten().collect::<Vec<_>>());
    Ok(page)
}
async fn entries(hub: &Hub, p: &Value) -> Result<Value, Value> {
    let th = s(p, "thread");
    // a thread of a linked machine, as this hub mirrors it: its page from the mirror (no asks or live text here)
    if th.contains('~') && !hub.model().await.threads.contains_key(th) { if let Some(f) = hub.far().filter(|f| f.has(th)) {
        let mut r = far_entries(hub, &f, th, p, far_bot(hub, th))?; let join = with_far(hub, "", |_, un, _| un.far.clone());
        if let Some(es) = r["entries"].as_array_mut() { push_projects(hub, es); }
        if let Some(t) = thread_row_from_snap(hub, None, th, &HashMap::new(), &join) { r["thread"] = t } // (the mirror knows its title, project and machine)
        if live::asked(p) && s(p, "before").is_empty() { r["paras"] = json!([]) }
        return Ok(r) } }
    let before: u64 = s(p, "before").parse().unwrap_or(0);
    let bot = bot_chat(th);
    let (snap, ents_snap, paras) = {
        let m = hub.model().await;
        let snap = ThreadSnap::capture(hub.store.path(), &m, th).ok_or_else(|| err("unknown thread"))?;
        let ents_snap = m.data_snap(th, before);
        // with the model held, as `Paras::committed` runs: the page holds a reply's paragraphs or its message, never both and never neither
        let paras = (before == 0 && live::asked(p)).then(|| (hub.paras.shown(th), m.threads.get(th).map(|t| t.turn.clone()).unwrap_or_default()));
        (snap, ents_snap, paras)
    };
    let resolved = ents_snap.resolve();
    let picks = resolved.page_picks(before, limit_of(p, 32, 32));
    let older_picks = if bot {
        picks.picks.iter().min_by_key(|e| e.ord).copied().filter(|e| e.ord > 1).map(|oldest| resolved.page_picks_before_ent(oldest, 32))
    } else { None };
    let asks = open_ask_counts(hub);
    let thread = thread_json_from_snap(hub, th, &snap, &asks);
    let page = crate::model::Model::hydrate_page(&hub.store, picks).map_err(err)?;
    let ids: HashSet<u64> = page.ids.iter().copied().collect();
    let mut rows: Vec<&crate::model::Row> = page.rows.iter().filter(|r| ids.contains(&r.ord) && r.thread == th).collect();
    rows.sort_by_key(|r| r.ord);
    let backend = if bot {
        let mut older_rows = older_picks.and_then(|op| crate::model::Model::hydrate_page(&hub.store, op).ok()).map(|p| p.rows).unwrap_or_default();
        older_rows.retain(|r| r.thread == th);
        match oldest_ent(&page.rows).filter(|e| e.seq > 1 && !crate::present::thread::names_turn(&older_rows)) {
            Some(e) => backend_from(th, &page.rows, bot_turn_before(hub, th, e.seq as usize - 1).await),
            None => backend_of(th, &page.rows, older_rows),
        }
    } else { HashSet::new() };
    // routine bookkeeping and a warning said again are no entries; the person's message carries its turn's snapshot (`present::thread::Noise`, `restore_points`)
    let mut all: Vec<&crate::model::Row> = page.rows.iter().filter(|r| r.thread == th).collect(); all.sort_by_key(|r| r.ord);
    let mut noise = crate::present::thread::Noise::default();
    let quiet: HashSet<&str> = all.iter().filter(|r| !noise.shown(r.kind == "msg", &r.role, &r.akind, &r.text)).map(|r| r.id.as_str()).collect();
    let points = crate::present::thread::restore_points(all.iter().map(|r| (r.id.as_str(), r.kind == "msg", r.role.as_str(), r.akind.as_str(), r.text.as_str())));
    let models_cat = std::cell::OnceCell::new();
    let mut id_counts: HashMap<&str, usize> = HashMap::new();
    for r in &rows { if !r.id.is_empty() { *id_counts.entry(r.id.as_str()).or_insert(0) += 1; } }
    let mut out: Vec<Value> = rows.iter().filter(|r| !quiet.contains(r.id.as_str())).filter_map(|r| { let mut e = row_entry_hid_with(r, bot, &backend, &models_cat)?;
        if !r.id.is_empty() && id_counts.get(r.id.as_str()).copied().unwrap_or(0) > 1 { e["id"] = json!(format!("{}@{}", r.id, r.seq)); }
        // a user message's images are on its log line
        if r.kind == "msg" && e["kind"] == "user" { if let Some(a) = attachments_of(hub, r) { e["attachments"] = a } if let Some(p) = points.get(&r.id) { e["restore"] = p.clone() } }
        Some(e) }).collect();
    // older entries exist when the page read more ordinals than it returns (its lookahead) or has rows below it
    let more = page.below > 0 || page.rows.iter().map(|r| r.ord).collect::<HashSet<_>>().len() > ids.len();
    // (the oldest the page read, shown or not: what this thread sent into another takes a place on it too)
    let next = if more { ids.iter().min().map(|o| json!(o.to_string())).unwrap_or(Value::Null) } else { Value::Null };
    if before == 0 {
        out.extend(open_asks_for(hub, th).await);
    }
    enrich_replies(hub, th, &mut out).await;
    enrich_launched(hub, th, &mut out).await;
    push_projects(hub, &mut out);
    let mut resp = entries_response(thread, out, next);
    if let Some((rows, turn)) = paras { resp["paras"] = live::wire(&live::said_in(hub, th, bot, rows).await); resp["turn"] = json!(turn) }
    if before == 0 {
        let now_s = now_ms() / 1000;
        let read_meta = |st: &crate::state::State| {
            let tok_pre = {
                let ep = format!(
                    "{}{}",
                    st.settings.get("tok.epoch").map(String::as_str).unwrap_or(""),
                    st.settings.get("tok.recount").map(String::as_str).unwrap_or(""),
                );
                if ep.is_empty() { "tok.".to_string() } else { format!("tok.{ep}.") }
            };
            let spent_nano = crate::present::tokstats::totals(
                st.settings.get(&format!("{tok_pre}t.{th}")).map(String::as_str).unwrap_or(""),
            ).1;
            let budget = crate::agents::budget::picture(
                st.settings.get(&crate::agents::budget::paused_key(th)).map(String::as_str).unwrap_or(""),
                st.settings.get(crate::agents::budget::DEFAULT_KEY).map(String::as_str).unwrap_or(""),
                st.settings.get(&crate::agents::budget::thread_key(th)).map(String::as_str).unwrap_or(""),
                spent_nano,
            );
            let zone = crate::present::thread::person_zone(st);
            let quota = crate::agents::quota::picture(
                st.settings.get(&crate::agents::quota::paused_key(th)).map(String::as_str).unwrap_or(""),
                st.settings.get(crate::agents::quota::FIVE_HOUR_KEY).map(String::as_str).unwrap_or(""),
                st.settings.get(crate::agents::quota::WEEKLY_KEY).map(String::as_str).unwrap_or(""),
                st.settings.get(&crate::agents::quota::override_key(th)).map(String::as_str).unwrap_or(""),
                now_s,
                &|r| zone.as_ref().map(|z| crate::present::thread::clock(r, now_s, z)).unwrap_or_default(),
            );
            let tok_chip = crate::present::keys::tok_chip(st, th);
            (budget, quota, tok_chip)
        };
        let (budget, quota, tok_chip) = crate::statehost::with_state_of(hub, read_meta)
            .or_else(|| crate::statehost::policies().and_then(|p| p.with_state(read_meta)))
            .unwrap_or_else(|| (Value::Null, Value::Null, String::new()));
        if !budget.is_null() { resp["budget"] = budget; }
        if !quota.is_null() { resp["quota"] = quota; }
        if !tok_chip.is_empty() { resp["tokChip"] = json!(tok_chip); }
    }
    Ok(resp)
}

/// The newest rows of a thread, oldest first.
async fn tail_of(hub: &Hub, th: &str) -> Vec<crate::model::Row> { let mut v = hub.tail(th, 48).await; v.sort_by_key(|r| r.ord); v }
fn noise_rows(rows: &[crate::model::Row]) -> impl Iterator<Item = (&str, bool, &str, &str, &str)> { rows.iter().map(|r| (r.id.as_str(), r.kind == "msg", r.role.as_str(), r.akind.as_str(), r.text.as_str())) }
/// Whether activity `act`, among the thread's newest rows, shows (`present::thread::Noise`: a warning said again word for word does not).
async fn noise_shows(hub: &Hub, th: &str, act: &str) -> bool {
    let rows = tail_of(hub, th).await; let mut n = crate::present::thread::Noise::default();
    for (id, msg, role, akind, text) in noise_rows(&rows) { let s = n.shown(msg, role, akind, text); if id == act { return s } }
    true
}
/// A turn's snapshot line was logged: the person's message it belongs to again, whole, now with its `restore` (Restore to before this). None when
/// it belongs to none (a turn no message of the person's started).
async fn restore_push(hub: &Hub, th: &str, act: &str) -> Option<Value> {
    let rows = tail_of(hub, th).await;
    let upto = rows.iter().position(|r| r.id == act)?;
    let points = crate::present::thread::restore_points(noise_rows(&rows[..=upto]));
    let r = rows[..upto].iter().rev().find(|r| r.kind == "msg" && r.role == "user" && points.contains_key(&r.id))?;
    let mut en = row_entry_hid(r, bot_chat(th), &HashSet::new())?;
    if let Some(a) = attachments_of(hub, r) { en["attachments"] = a }
    en["restore"] = points[&r.id].clone();
    enrich_launched(hub, th, std::slice::from_mut(&mut en)).await;
    Some(en)
}

/// The person's message each of these replies answers (`replyTo`, present/replyref.rs), from `reply.msg.<th>/*`.
async fn enrich_replies(hub: &Hub, th: &str, entries: &mut [Value]) {
    use crate::present::replyref::{attach, key};
    let keys: Vec<(usize, String)> = entries.iter().enumerate().filter(|(_, e)| e["kind"] == "assistant")
        .filter_map(|(i, e)| e["id"].as_str().filter(|id| !id.is_empty()).map(|id| (i, key(th, id)))).collect();
    if keys.is_empty() { return }
    let exact: Vec<&str> = keys.iter().map(|(_, k)| k.as_str()).collect();
    let map = hub.settings_batch(&[], &exact).await;
    for (i, k) in &keys { if let Some(raw) = map.get(k) { attach(&mut entries[*i], raw) } }
}
/// The same on the entries of a mirrored thread, from its mirror's state.
fn enrich_replies_far(hub: &Hub, th: &str, entries: &mut [Value]) {
    if !entries.iter().any(|e| e["kind"] == "assistant") { return }
    hub.mirrors().shown(|far| {
        let Some((_, st)) = machines::holder(far, th) else { return };
        for en in entries.iter_mut().filter(|e| e["kind"] == "assistant") {
            let k = crate::present::replyref::key(th, en["id"].as_str().unwrap_or(""));
            if let Some(raw) = st.settings.get(&k) { crate::present::replyref::attach(en, raw) }
        }
    });
}

/// Attach `launched` thread pills onto user/assistant entries of a local thread from `launched.msg.<th_id>/*`.
async fn enrich_launched(hub: &Hub, th: &str, entries: &mut [Value]) {
    let keys: Vec<_> = entries.iter()
        .filter(|e| matches!(e["kind"].as_str(), Some("user" | "assistant")))
        .filter_map(|e| e["id"].as_str().filter(|id| !id.is_empty()))
        .map(|id| crate::present::launched::key(th, id))
        .collect();
    if keys.is_empty() { return }
    let exact: Vec<_> = keys.iter().map(String::as_str).collect();
    let map = hub.settings_batch(&[], &exact).await;
    if map.is_empty() {
        return;
    }
    let tids = map.values().flat_map(|raw| crate::present::launched::parse_records(raw))
        .map(|r| r.thread_id).collect();
    let live = live_launched_names(hub, &tids).await;
    for en in entries.iter_mut() {
        if !matches!(en["kind"].as_str(), Some("user" | "assistant")) {
            continue;
        }
        let id = en["id"].as_str().unwrap_or("");
        if id.is_empty() {
            continue;
        }
        let k = crate::present::launched::key(th, id);
        let Some(raw) = map.get(&k) else { continue };
        let text = en["text"].as_str().unwrap_or("");
        let push_urls = crate::present::launched::push_urls(en.get("push"));
        let items = crate::present::launched::for_entry(raw, text, &push_urls, |tid| live.get(tid).cloned());
        if !items.is_empty() {
            en["launched"] = Value::Array(items);
        }
    }
}

/// Attach `launched` thread pills onto entries of a mirrored far thread from its mirror state.
fn enrich_launched_far(hub: &Hub, th: &str, entries: &mut [Value]) {
    if entries.is_empty() || !entries.iter().any(|e| matches!(e["kind"].as_str(), Some("user" | "assistant"))) {
        return;
    }
    hub.mirrors().shown(|far| {
        let Some((_, st)) = machines::holder(far, th) else { return };
        for en in entries.iter_mut() {
            if !matches!(en["kind"].as_str(), Some("user" | "assistant")) {
                continue;
            }
            let id = en["id"].as_str().unwrap_or("");
            if id.is_empty() {
                continue;
            }
            let k = crate::present::launched::key(th, id);
            let Some(raw) = st.settings.get(&k) else { continue };
            let text = en["text"].as_str().unwrap_or("");
            let push_urls = crate::present::launched::push_urls(en.get("push"));
            let items = crate::present::launched::for_entry(raw, text, &push_urls, |tid| crate::present::launched::live(st, tid));
            if !items.is_empty() {
                en["launched"] = Value::Array(items);
            }
        }
    });
}

async fn live_launched_names(hub: &Hub, tids: &HashSet<String>) -> HashMap<String, crate::present::launched::Live> {
    if tids.is_empty() { return HashMap::new() }
    if let Some(names) = crate::statehost::with_state_of(hub, |st| {
        tids.iter().filter_map(|id| crate::present::launched::live(st, id).map(|v| (id.clone(), v))).collect()
    }) {
        return names;
    }
    let m = hub.model().await;
    tids.iter().filter_map(|id| {
        let t = m.threads.get(id).filter(|t| !t.deleted)?;
        let name = m.projects.get(&t.project).map(|p| p.title.clone()).unwrap_or_default();
        Some((id.clone(), crate::present::launched::Live { title: t.title.clone(), project: t.project.clone(), name }))
    }).collect()
}

/// Live entry update when `launched.msg.<th_id>/<msg_id>` or `reply.msg.<th_id>/<msg_id>` is written: re-send the full target entry
/// with its updated `launched` pills so connected Web/iOS/Android clients update it in place.
async fn entry_again(hub: &Hub, th: &str, msg_id: &str, raw_val: &str) -> Option<Value> {
    let bot = bot_chat(th);
    let mut rows = {
        let (u_seqs, a_seqs) = {
            let m = hub.model().await;
            (m.recent_user_seqs(th), m.recent_assistant_seqs(th))
        };
        let mut seqs = Vec::with_capacity(u_seqs.len() + a_seqs.len());
        seqs.extend(u_seqs);
        seqs.extend(a_seqs);
        if !seqs.is_empty() {
            seqs.sort_unstable();
            seqs.dedup();
            let ents: Vec<crate::model::Ent> = seqs
                .into_iter()
                .map(|seq| crate::model::Ent { seq, ord: seq })
                .collect();
            crate::model::hydrate_rows(&hub.store, &ents, false).unwrap_or_default()
        } else {
            Vec::new()
        }
    };
    if !rows.iter().any(|r| r.thread == th && r.kind == "msg" && r.id == msg_id) {
        rows = tail_of(hub, th).await;
    }
    let r = rows.iter().rev().find(|r| r.thread == th && r.kind == "msg" && r.id == msg_id)?;
    let backend = if bot && r.role == "assistant" && !crate::present::thread::told_row(&r.id) && bot_turn_before(hub, th, r.seq as usize - 1).await.backend {
        HashSet::from([r.id.clone()])
    } else {
        HashSet::new()
    };
    let mut en = row_entry_hid(r, bot, &backend)?;
    if en["kind"] == "user" {
        if let Some(a) = attachments_of(hub, r) {
            en["attachments"] = a;
        }
        let tail = tail_of(hub, th).await;
        let points = crate::present::thread::restore_points(noise_rows(&tail));
        if let Some(p) = points.get(&r.id) {
            en["restore"] = p.clone();
        }
    }
    enrich_replies(hub, th, std::slice::from_mut(&mut en)).await;
    let recs = crate::present::launched::parse_records(raw_val);
    let tids = recs.into_iter().map(|r| r.thread_id).collect();
    let live = live_launched_names(hub, &tids).await;
    let text = en["text"].as_str().unwrap_or("");
    let push_urls = crate::present::launched::push_urls(en.get("push"));
    let items = crate::present::launched::for_entry(raw_val, text, &push_urls, |tid| live.get(tid).cloned());
    if !items.is_empty() {
        en["launched"] = Value::Array(items);
    }
    Some(en)
}
/// Desktop uploads use trailing paths instead of a MessageAttached event.
/// Only expose IDs for this thread's own uploads, never arbitrary local paths.
fn desktop_images(home: &std::path::Path, thread: &str, text: &str) -> Option<Value> {
    if !text.contains("[attachment: ") { return None }
    let dir = crate::files::attach::dir(home, thread);
    let th = crate::files::attach::safe(thread);
    let mut images = vec![];
    for path in crate::agents::inputs::att_paths(text) {
        let mime = crate::agents::inputs::mime(&path);
        if mime.is_empty() { continue }
        let p = std::path::Path::new(&path);
        if p.parent() != Some(dir.as_path()) { return None }
        let file = p.file_name()?.to_str()?;
        let (_, name) = file.split_once('-')?;
        images.push(json!({"id":format!("{th}~{file}"),"name":name,"mime":mime}));
    }
    (!images.is_empty()).then(|| Value::Array(images))
}

/// A user message's images: on its own line (the built-in turn.start) or on the MessageAttached line the agents' turn.start commits a few lines after it.
fn attachments_of(hub: &Hub, r: &crate::model::Row) -> Option<Value> {
    let line = r.seq as usize - 1;
    if let Some(cached) = hub.store.cached_attachments(line) { return cached }
    let own = hub.store.get(line).ok()?;
    if own.contains("\"attachments\"") {
        let res = serde_json::from_str::<Value>(&own).ok().and_then(|v| v.get("attachments").cloned());
        hub.store.cache_attachments(line, res.clone());
        return res;
    }
    let store_len = hub.store.len();
    let hi = (line + 14).min(store_len);
    let mut found = None;
    for l in hub.store.range(line + 1, hi).ok()? {
        if l.contains("\"MessageAttached\"") {
            if let Ok(v) = serde_json::from_str::<Value>(&l) {
                if v["$"] == "MessageAttached" && v["thread"] == r.thread && v["msg"] == r.id { found = v.get("attachments").cloned(); break }
            }
        }
    }
    if found.is_none() { found = desktop_images(&hub.cfg.home, &r.thread, &r.text); }
    // A miss is final once the whole scan window is in the append-only log.
    if found.is_some() || store_len >= line + 14 {
        hub.store.cache_attachments(line, found.clone());
    }
    found
}

fn dirs(p: &Value) -> Result<Value, Value> {
    let home = crate::plat::dirs::home().unwrap_or_else(|| if cfg!(windows) { "C:\\".into() } else { "/".into() });
    let want = s(p, "path"); let path = crate::plat::fs::canonicalize(if want.is_empty() { home.as_str() } else { want }).map_err(|_| err("no such folder"))?;
    let mut names: Vec<String> = std::fs::read_dir(&path).map_err(|_| err("cannot read that folder"))?.flatten()
        .filter(|e| e.file_type().map_or(false, |t| t.is_dir()) || e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.')).collect();
    names.sort_by_key(|n| n.to_lowercase()); names.truncate(1000);
    Ok(json!({"path":path.to_string_lossy(),"parent":path.parent().map(|x| x.to_string_lossy().into_owned()),"dirs":names}))
}

// ---- writes: the hub's own RPCs, run as this connection ----
#[inline(never)]
fn rpc<'a>(hub: &'a Arc<Hub>, c: &'a mut Conn, m: &'a str, p: Value) -> crate::api::Fut<'a, Result<Value, Value>> {
    Box::pin(rpc_inner(hub, c, m, p))
}
async fn rpc_inner(hub: &Arc<Hub>, c: &mut Conn, m: &str, p: Value) -> Result<Value, Value> {
    // a thing on a linked machine (`<link>~<id>`, or `on`) goes there and its owner's answer comes back (net/rpc.rs `Router::ask`)
    let r = match hub.far_ask(c.client, m, &p).await {
        Some(r) => r,
        None => hub.request_here(c, &json!({"id":0,"m":m,"p":p})).await.into_iter().find(|v| v["t"] == "reply").ok_or_else(|| err("no answer"))?,
    };
    if r["ok"] == true { Ok(r) } else { Err(err_from_rpc(&r)) }
}
/// A press on a sidebar row (present/sections.rs `act`): its settings are written. `no`: what to say when the row or its target is not there.
async fn side_act(hub: &Arc<Hub>, c: &mut Conn, a: &str, v: &str, no: &str) -> Result<(), Value> {
    let Some(pol) = crate::statehost::policy_for(hub) else { return Err(err("state is starting")) };
    let now = crate::hub::now_ms() / 1000;
    let m = hub.mirrors();
    let sets = m.shown(|far| pol.with_state(|st| {
        if a == "project-fold" {
            // Match sidebar.sections even if a root is offline or its metadata is still warming.
            let _roots = crate::mirror::NonblockingRootsGuard::enter();
            let reg = crate::net::registry::cached_arc();
            let (_, cm, _) = crate::present::screen::shared_join_and_merged(st, far, m, &reg);
            crate::present::sections::cached_project_fold(st, &cm, v, now)
        } else {
            crate::present::merged::merged_of(st, far, m, |rows| crate::present::sections::act(st, &rows, a, v, &json!({}), now))
        }
    })).flatten().ok_or_else(|| err(no))?.sets;
    for (k, val) in sets { rpc(hub, c, "setting.set", json!({"key":k,"value":val})).await?; }
    Ok(())
}
fn safe_id(x: &str) -> bool { !x.is_empty() && x.len() <= 64 && x.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:".contains(c)) }
// A clientId names a retry only in its original thread. Several hubs can share this process.
type SentKey = (std::path::PathBuf, String, String);
static SENT: Mutex<Option<(HashMap<SentKey, Value>, VecDeque<SentKey>)>> = Mutex::new(None);
fn sent_key(hub: &Hub, thread: &str, id: &str) -> SentKey { (hub.store.path().to_owned(), thread.into(), id.into()) }
fn remember(hub: &Hub, thread: &str, id: &str, entry: &Value) {
    let key = sent_key(hub, thread, id);
    let mut g = SENT.lock().unwrap(); let (m, q) = g.get_or_insert_with(Default::default);
    if m.insert(key.clone(), entry.clone()).is_none() {
        q.push_back(key);
        if q.len() > 2000 { if let Some(o) = q.pop_front() { m.remove(&o); } }
    }
}
fn recalled(hub: &Hub, thread: &str, id: &str) -> Option<Value> {
    SENT.lock().unwrap().as_ref().and_then(|(m, _)| m.get(&sent_key(hub, thread, id)).cloned())
}

/// What a restart does to `SENT`, for this hub alone.
#[cfg(test)] fn forget_sent(hub: &Hub) { if let Some((m, _)) = SENT.lock().unwrap().as_mut() { m.retain(|k, _| k.0 != hub.store.path()) } }
/// Two clients can answer the same question before either sees it close.
/// Use the send guard in a separate namespace (a thread id contains no NUL).
pub(crate) async fn answering(hub: &Hub, ask: &str) -> tokio::sync::OwnedMutexGuard<()> {
    alone(sent_key(hub, "\0ask", ask)).await
}

/// One send of an id at a time: the same message asked again while the first is still on its way (a new line, an impatient retry) waits here and finds it posted.
async fn alone(key: SentKey) -> tokio::sync::OwnedMutexGuard<()> {
    static AT_WORK: Mutex<Option<HashMap<SentKey, std::sync::Weak<tokio::sync::Mutex<()>>>>> = Mutex::new(None);
    let gate = {
        let mut g = AT_WORK.lock().unwrap(); let m = g.get_or_insert_with(Default::default);
        m.retain(|_, w| w.strong_count() > 0);
        match m.get(&key).and_then(std::sync::Weak::upgrade) { Some(x) => x, None => { let x = Arc::new(tokio::sync::Mutex::new(())); m.insert(key, Arc::downgrade(&x)); x } }
    };
    gate.lock_owned().await
}
/// What a `thread.create` with this clientId names its thread by, on the machine the project is on (commands/plan.rs `create`).
fn client_key(id: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(&Sha256::digest(format!("thread.create\0{id}"))[..16])
}
/// The entry of a message the thread's log already has (`recalled` forgets with the process): asked before anything of the send is stored, so a
/// retry after a restart leaves no second copy of its pictures and wakes nobody it names again.
async fn stored_entry(hub: &Arc<Hub>, thread: &str, id: &str) -> Option<Value> {
    let recent = if hub.has_recent_message(thread, id).await { hub.tail(thread, 128).await.into_iter().find(|r| r.kind == "msg" && r.id == id) } else { None };
    // further back, or removed since: where the list says it was posted (posted.rs)
    let r = match recent { Some(r) => r, None => { let seq = posted::find(hub, thread, id).await?; crate::model::Model::hydrate_row(&hub.store, crate::model::Ent { seq, ord: 0 }, false).ok()? } };
    let r = &Some(r).filter(|r| r.role == "user")?;
    let mut e = row_entry(r, bot_chat(thread)).filter(|e| e["kind"] == "user")?;
    if let Some(a) = attachments_of(hub, r) { e["attachments"] = a }
    e["clientId"] = json!(id);
    Some(e)
}

const MAX_ATTACH: usize = 8;
pub(crate) const MAX_ATTACH_BYTES: usize = 8 << 20;
pub(crate) fn mime_ok(m: &str) -> bool { matches!(m, "image/jpeg" | "image/png" | "image/webp" | "image/gif" | "image/heic" | "image/heif" | "video/mp4" | "video/quicktime" | "video/webm" | "video/x-m4v" | "video/3gpp") }
pub(crate) fn mime_of(name: &str) -> &'static str { match name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() { "jpg" | "jpeg" => "image/jpeg", "png" => "image/png", "webp" => "image/webp", "gif" => "image/gif", "heic" => "image/heic", "heif" => "image/heif", "mp4" => "video/mp4", "mov" => "video/quicktime", "webm" => "video/webm", "m4v" => "video/x-m4v", "3gp" => "video/3gpp", _ => "application/octet-stream" } }
/// What can be said of a message's images before any is stored: how many, how large, their kinds, and that those named by `key` are all here for `thread`.
fn attachments_ok(hub: &Hub, thread: &str, xs: &[Value]) -> Result<(), Value> {
    if xs.len() > MAX_ATTACH { return Err(err(format!("at most {MAX_ATTACH} images in a message"))) }
    if xs.iter().map(|x| s(x, "data").len()).sum::<usize>() > 36 << 20 { return Err(err("attachments too large for one message")) }
    if xs.iter().any(|x| x["key"].is_string() && crate::files::waiting::whole(&hub.cfg.home, thread, x).is_none()) { return Err(json!({"message":"a picture has to go up again","errorCode":"attachment.gone"})) }
    if xs.iter().any(|x| !mime_ok(s(x, "mime"))) { return Err(err("images and videos only: jpeg, png, webp, gif, heic, mp4, mov, webm, m4v")) }
    Ok(())
}
/// What the agent is told of a message with images: its text, then a line for each.
fn with_image_lines(text: &str, paths: &[String]) -> String {
    if paths.is_empty() { return String::new() }
    format!("{}{}{}", text, if text.is_empty() { "" } else { "\n\n" }, paths.iter().map(|p| format!("[attachment: {p}]")).collect::<Vec<_>>().join("\n"))
}
/// Stores a message's images under `<home>/attachments/<thread>/` (safe names, 0600) and returns their metadata and paths, and the names of those moved here that
/// went up before the message did (`{key, name, mime, bytes}` for `data`; files/waiting.rs). One of those that is not all here: `errorCode` attachment.gone, nothing stored.
fn store_attachments(hub: &Hub, thread: &str, list: &Value) -> Result<(Vec<Value>, Vec<String>, Vec<String>), Value> {
    use base64::Engine; use crate::plat::fs::{DirBuilderExt, OpenOptionsExt}; use std::io::Write;
    let Some(xs) = list.as_array() else { return Ok((vec![], vec![], vec![])) };
    attachments_ok(hub, thread, xs)?;
    let dir = crate::files::attach::dir(&hub.cfg.home, thread);
    let up = |x: &Value| x["key"].is_string();
    let (mut meta, mut paths, mut taken) = (vec![], vec![], vec![]);
    for x in xs {
        let (name, mime) = (s(x, "name"), s(x, "mime"));
        if let Some(stored) = up(x).then(|| crate::files::waiting::whole(&hub.cfg.home, thread, x)).flatten() {
            let (path, moved) = crate::files::waiting::take(&hub.cfg.home, thread, &stored).map_err(|_| err("cannot store the image"))?;
            meta.push(json!({"id":format!("{}~{}",crate::files::attach::safe(thread),stored),"name":name,"mime":mime,"bytes":x["bytes"]}));
            paths.push(path.to_string_lossy().into_owned()); if moved { taken.push(stored) }
            continue
        }
        let bytes = base64::engine::general_purpose::STANDARD.decode(s(x, "data")).map_err(|_| err("an image is not valid base64"))?;
        if bytes.is_empty() || bytes.len() > MAX_ATTACH_BYTES { return Err(err("an image must be 1 byte to 8 MB")) }
        let key = hex::encode(&crate::net::pairing::urandom(8));
        let stored = crate::files::waiting::stored(&key, name, mime);
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).map_err(|_| err("cannot store the image"))?;
        let path = dir.join(&stored);
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).and_then(|mut f| f.write_all(&bytes)).map_err(|_| err("cannot store the image"))?;
        meta.push(json!({"id":format!("{}~{}",crate::files::attach::safe(thread),stored),"name":name,"mime":mime,"bytes":bytes.len()}));
        paths.push(path.to_string_lossy().into_owned());
    }
    Ok((meta, paths, taken))
}
/// Feature `reply`: `replyTo {id, text}` on a send is the desktop's Reply (session/composer.rs): the message answered and its text as the phone shows it. The hub keeps the
/// `<in_reply_to msg=… chars=…>` block ahead of what the person wrote (bots/reply.rs `wrap`), so the agent reads the same as from the desktop.
fn wrapped_reply(reply: &Value, body: &str) -> Option<String> {
    let (id, quoted) = (reply["id"].as_str().unwrap_or("").trim(), reply["text"].as_str().unwrap_or(""));
    if id.is_empty() || quoted.trim().is_empty() || body.trim().is_empty() || id.contains(char::is_whitespace) || id.contains('>') { return None }
    Some(crate::bots::reply::wrap(id, quoted, body))
}
async fn send_message(hub: &Arc<Hub>, c: &mut Conn, thread: &str, text: &str, client_id: &str, attachments: &Value, voice: &Value, reply: &Value) -> Result<Value, Value> {
    let has = attachments.as_array().map_or(false, |a| !a.is_empty());
    if text.trim().is_empty() && !has { return Err(err("empty message")) }
    // a command of the composer is never a message: an app that does not know `composer.run` would post a side question to the thread, or a secret to the log
    if crate::session::composer::word_of(text).is_some() { return Err(err("This app is too old for this composer command. Update it. Nothing was sent.")) }
    if !client_id.is_empty() { if !safe_id(client_id) { return Err(err("clientId: letters, digits and - _ . : only, 64 at most")) } }
    let _alone = if client_id.is_empty() { None } else { Some(alone(sent_key(hub, thread, client_id)).await) };
    if !client_id.is_empty() { if let Some(e) = recalled(hub, thread, client_id) { return Ok(e) } }
    let far = machines::is_far(thread);
    if far { if !hub.far().map_or(false, |f| f.has(thread)) { return Err(err("unknown thread")) } if has { return Err(err(crate::files::attach::IMAGES_HERE)) } }
    else if !hub.model().await.threads.get(thread).map_or(false, |t| !t.deleted) { return Err(err("unknown thread")) }
    if !far && !client_id.is_empty() { if let Some(e) = stored_entry(hub, thread, client_id).await { remember(hub, thread, client_id, &e); return Ok(e) } }
    let (meta, paths, taken) = store_attachments(hub, thread, attachments)?;
    let body = text; let wrapped = wrapped_reply(reply, body); let text = wrapped.as_deref().unwrap_or(body);
    let agent_text = with_image_lines(text, &paths);
    let msg = if client_id.is_empty() { format!("m{}-{}", now_ms(), hub.fresh_client()) } else { client_id.to_string() };
    let mut p = json!({"thread":thread,"text":text,"msg":msg});
    if !meta.is_empty() { p["attachments"] = json!(meta); p["agentText"] = json!(agent_text) }
    if voice.is_object() { p["voice"] = voice.clone() } // dictated (voice/mark.rs): the agent is told
    let noted = !far && !client_id.is_empty(); // (a thread of another machine: its own hub notes it, agents/mod.rs `turn_start`)
    if noted { posted::note(hub, thread, &msg).await }
    if let Err(e) = rpc(hub, c, "turn.start", p).await {
        // an error is no proof that the message is not in the log: a running agent of another provider is told of it only after its commit (agents/mod.rs
        // `user`, `steer_as`), and a thread's worker can end while its commit is still on the way. So: what is queued is written, then a look.
        if !taken.is_empty() && hub.ping_writer().await.is_ok() && !hub.has_recent_message(thread, &msg).await {
            for f in &taken { crate::files::waiting::put_back(&hub.cfg.home, thread, f) }
        }
        return Err(e)
    }
    if noted { posted::done(hub, thread, &msg).await }
    let mut e = user_entry(&msg, text, now_ms());
    with_refs(&mut e); if !far { with_skill_refs(&mut e, thread) } with_attached(&mut e, body);
    if voice.is_object() { e["voice"] = voice.clone() }
    if !meta.is_empty() { e["attachments"] = json!(meta) }
    if !client_id.is_empty() { e["clientId"] = json!(client_id); remember(hub, thread, client_id, &e) }
    Ok(e)
}
/// Feature `replyImages`: the images a reply names (a path on a line, in backticks, a list, bold, `~/`, `![alt](path)`, a folder then its files),
/// the desktop's own list (`files::mimg::paths`, in the message's spelling), as `images`; the phone draws each and reads it with `message.image`.
fn with_images(en: &mut Value, text: &str, thread: &str) {
    if !crate::files::mimg::may(text) { return }
    // a linked machine's message: its paths are that machine's, and the picture is asked for through its thread (`<link>~<thread>|<entry>`)
    let far = thread.contains('~');
    let p = if far { crate::files::mimg::peer_paths(text) } else { crate::files::mimg::paths(text) };
    if far && !p.is_empty() { en["imageEntry"] = json!(format!("{thread}|{}", s(en, "id"))) }
    if !p.is_empty() { en["images"] = json!(p) }
}
/// Feature `fileLinks`: the files a reply names that this hub serves (`files::share::linkable`: under a project, no secret), as
/// `files: [{path, name, size, open}]`; a client draws each `path` in the text as a link and reads it from `/file?path=` (ranged).
/// A mirrored thread's paths are another machine's, so a file of the same name here says nothing about them.
fn with_files(en: &mut Value, text: &str, thread: &str) {
    if thread.contains('~') { return }
    let f = crate::files::share::linkable(text);
    if !f.is_empty() { en["files"] = json!(f) }
}
/// `message.image {entry, path}` → `{mime, data}`: an image a reply names, from the snapshot the hub kept of it (the desktop's /message-image:
/// the message's own text grants the path, a deleted thread's answers nothing), so it reads the same over the relay as on the tailnet.
async fn message_image(hub: &Arc<Hub>, p: &Value) -> Result<Value, Value> {
    use base64::Engine;
    let (entry, path) = (s(p, "entry"), s(p, "path"));
    let snap = match crate::files::imgroutes::snapshot_state(hub, None, entry, path).await {
        Some(Ok(snap)) => snap,
        Some(Err(_)) => return Err(json!({"pending":true, "message":"image pending"})),
        None => return Err(err("image unavailable")),
    };
    let file = snap.path.clone();
    let bytes = tokio::task::spawn_blocking(move || std::fs::read(&file)).await.map_err(|_| err("image unavailable"))?.map_err(|_| err("image unavailable"))?;
    if bytes.len() > MAX_ATTACH_BYTES { return Err(err("image too large for the phone")) }
    let mime = crate::files::fm::ctype(&snap.path.to_string_lossy());
    let sha = crate::files::blob::register_bytes(&hub.cfg.home, snap.path, mime, &bytes);
    let mut out = json!({"mime":mime,"sha256":sha,"bytes":bytes.len(),"blob":format!("/blob/{sha}")});
    if p["metaOnly"] != true { out["data"] = json!(base64::engine::general_purpose::STANDARD.encode(bytes)); }
    Ok(out)
}
/// `attachment.get {id}`: an image a message carries, from the thread's folder; the id names the thread and the stored file.
fn attachment_get(hub: &Hub, p: &Value) -> Result<Value, Value> {
    use base64::Engine;
    let id = s(p, "id");
    let Some((th, file)) = id.split_once('~') else { return Err(err("unknown attachment")) };
    let clean = |x: &str| !x.is_empty() && x.len() <= 220 && x.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) && !x.starts_with('.');
    if !clean(th) || !crate::files::attach::stored_ok(file) { return Err(err("unknown attachment")) }
    let path = hub.cfg.home.join("attachments").join(th).join(file);
    let meta = std::fs::metadata(&path).map_err(|_| err("unknown attachment"))?;
    if !meta.is_file() || meta.len() as usize > MAX_ATTACH_BYTES { return Err(err("unknown attachment")) }
    let bytes = std::fs::read(&path).map_err(|_| err("unknown attachment"))?;
    let mime = match mime_of(file) { "application/octet-stream" => crate::files::webimg::kind(&bytes).unwrap_or("application/octet-stream"), m => m };
    let sha = crate::files::blob::register_bytes(&hub.cfg.home, path, mime, &bytes);
    let mut out = json!({"mime":mime,"sha256":sha,"bytes":bytes.len(),"blob":format!("/blob/{sha}")});
    if p["metaOnly"] != true { out["data"] = json!(base64::engine::general_purpose::STANDARD.encode(bytes)); }
    Ok(out)
}

#[inline(never)]
fn call_core_boxed<'a>(hub: &'a Arc<Hub>, c: &'a mut Conn, m: &'a str, p: &'a Value, is_browser: bool) -> crate::api::Fut<'a, Result<Value, Value>> {
    Box::pin(call_core(hub, c, m, p, is_browser))
}

async fn call(hub: &Arc<Hub>, c: &mut Conn, m: &str, p: &Value, is_browser: bool) -> Result<Value, Value> {
    if let Some(r) = ext::call_fast(hub, c, m, p, is_browser).await {
        return r;
    }
    call_core_boxed(hub, c, m, p, is_browser).await
}

#[derive(Clone, PartialEq, Eq)]
struct SidebarSectionsKey {
    store_path: std::path::PathBuf,
    sidebar_rev: u64,
    jump_rev: u64,
    page_usage_rev: u64,
    mirrors_gen: u64,
    mirrors_state_gen: u64,
    mirrors_names: Vec<(String, String)>,
    registry_fp: u64,
    roots_gen: u64,
    hw_gen: u64,
    machine: String,
    open: Vec<String>,
    query: String,
    page: String,
    page_done: bool,
    want_jump: bool,
}

pub(super) struct CachedSidebarSections {
    pub value: Value,
    json_bytes: std::sync::OnceLock<Arc<str>>,
    cbor_bytes: std::sync::OnceLock<Arc<[u8]>>,
}

impl CachedSidebarSections {
    fn new(value: Value) -> Self {
        Self {
            value,
            json_bytes: std::sync::OnceLock::new(),
            cbor_bytes: std::sync::OnceLock::new(),
        }
    }
    pub(super) fn json(&self) -> &Arc<str> {
        self.json_bytes.get_or_init(|| Arc::from(self.value.to_string().into_boxed_str()))
    }
    pub(super) fn cbor(&self) -> &[u8] {
        self.cbor_bytes.get_or_init(|| {
            let mut o = Vec::new();
            cbor_plain(&self.value, &mut o);
            Arc::from(o)
        })
    }
}

/// The lists, beside `sidebar.sections`, that a client reads again and again and may name (`have`), to be sent what changed in them
/// (docs/PHONE-DATA.md, Byte patches). They are answered in the socket's own loop; each keeps up to two replies for the connection.
fn patched(method: &str) -> Option<&'static str> {
    match method { "swarm.list" => Some("swarm.list"), "focus.get" => Some("focus.get"), _ => None }
}

/// A JSON reply around a result that is text already.
fn reply_text(id: &Value, result: &str) -> Message {
    let id = id.to_string();
    let mut s = String::with_capacity(38 + id.len() + result.len());
    s.push_str("{\"t\":\"reply\",\"id\":");
    s.push_str(&id);
    s.push_str(",\"ok\":true,\"result\":");
    s.push_str(result);
    s.push('}');
    Message::Text(s.into())
}

/// Pack a `sidebar.sections` reply directly from a cached entry without cloning `Value`
/// or re-serializing the cached payload on hits. Wire-identical to `pack(&rpc_reply(id, Ok(v)), json_mode)`.
pub(super) fn pack_reply_cached(id: &Value, entry: &CachedSidebarSections, json_mode: bool) -> Message {
    if json_mode {
        reply_text(id, entry.json())
    } else {
        let res_b = entry.cbor();
        let mut o = Vec::with_capacity(32 + res_b.len());
        head(&mut o, 5, 4);
        head(&mut o, 3, 1); o.extend_from_slice(b"t");
        head(&mut o, 3, 5); o.extend_from_slice(b"reply");
        head(&mut o, 3, 2); o.extend_from_slice(b"id");
        cbor_plain(id, &mut o);
        head(&mut o, 3, 2); o.extend_from_slice(b"ok");
        o.push(0xf5);
        head(&mut o, 3, 6); o.extend_from_slice(b"result");
        o.extend_from_slice(res_b);
        Message::Binary(o.into())
    }
}

#[inline]
fn ago_next_change_s(now: u64, at: u64) -> u64 {
    let s = now.saturating_sub(at);
    if s < 60 {
        at.saturating_add(60)
    } else if s < 3600 {
        at.saturating_add((s / 60 + 1) * 60)
    } else if s < 86400 {
        at.saturating_add((s / 3600 + 1) * 3600)
    } else {
        at.saturating_add((s / 86400 + 1) * 86400)
    }
}

struct SidebarSectionsEntry {
    key: SidebarSectionsKey,
    valid_from: u64,
    valid_until: u64,
    value: Arc<CachedSidebarSections>,
}

#[derive(Clone, PartialEq, Eq)]
struct SidebarJumpKey {
    store_path: std::path::PathBuf,
    jump_rev: u64,
    mirrors_gen: u64,
    mirrors_state_gen: u64,
    mirrors_names: Vec<(String, String)>,
    registry_fp: u64,
    roots_gen: u64,
    hw_gen: u64,
    machine: String,
}

struct SidebarJumpEntry {
    key: SidebarJumpKey,
    valid_from: u64,
    valid_until: u64,
    value: Arc<Value>,
}

#[derive(Clone, PartialEq, Eq)]
struct SidebarGroupsToKey {
    store_path: std::path::PathBuf,
    projects_non_swarm_rev: u64,
    groups_settings_fp: u64,
    mirrors_gen: u64,
    mirrors_state_gen: u64,
    mirrors_names: Vec<(String, String)>,
    registry_fp: u64,
    roots_gen: u64,
    hw_gen: u64,
}

fn groups_settings_fp(st: &crate::state::State) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for (k, v) in st.settings_prefix("sidebar.group") {
        h = crate::ckpt::fnv_parts(&[&h.to_le_bytes(), k.as_bytes(), b"\0", v.as_bytes(), b"\xff"]);
    }
    h
}

struct SidebarGroupsToEntry {
    key: SidebarGroupsToKey,
    value: Arc<Value>,
}

#[derive(Clone, PartialEq, Eq)]
struct SidebarChatsKey {
    store_path: std::path::PathBuf,
    chats_rev: u64,
    projects_non_swarm_rev: u64,
}

struct SidebarChatsEntry {
    key: SidebarChatsKey,
    valid_from: u64,
    valid_until: u64,
    value: Arc<Value>,
}

const SIDEBAR_SECTIONS_CACHE_CAP: usize = 16;
const SIDEBAR_JUMP_CACHE_CAP: usize = 4;
const SIDEBAR_GROUPS_TO_CACHE_CAP: usize = 4;
const SIDEBAR_CHATS_CACHE_CAP: usize = 4;
static SIDEBAR_SECTIONS_CACHE: std::sync::LazyLock<Mutex<Vec<SidebarSectionsEntry>>> =
    std::sync::LazyLock::new(Default::default);
static SIDEBAR_JUMP_CACHE: std::sync::LazyLock<Mutex<Vec<SidebarJumpEntry>>> =
    std::sync::LazyLock::new(Default::default);
static SIDEBAR_GROUPS_TO_CACHE: std::sync::LazyLock<Mutex<Vec<SidebarGroupsToEntry>>> =
    std::sync::LazyLock::new(Default::default);
static SIDEBAR_CHATS_CACHE: std::sync::LazyLock<Mutex<Vec<SidebarChatsEntry>>> =
    std::sync::LazyLock::new(Default::default);
#[cfg(test)]
static SIDEBAR_SECTIONS_HITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(test)]
static SIDEBAR_GROUPS_TO_HITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(test)]
static SIDEBAR_CHATS_HITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(test)]
pub(super) fn sidebar_sections_cache_hits() -> u64 { SIDEBAR_SECTIONS_HITS.load(std::sync::atomic::Ordering::Relaxed) }
#[cfg(test)]
pub(super) fn sidebar_groups_to_cache_hits() -> u64 { SIDEBAR_GROUPS_TO_HITS.load(std::sync::atomic::Ordering::Relaxed) }
#[cfg(test)]
pub(super) fn sidebar_chats_cache_hits() -> u64 { SIDEBAR_CHATS_HITS.load(std::sync::atomic::Ordering::Relaxed) }
#[cfg(test)]
pub(super) fn sidebar_sections_cache_clear() {
    SIDEBAR_SECTIONS_CACHE.lock().unwrap().clear();
    SIDEBAR_JUMP_CACHE.lock().unwrap().clear();
    SIDEBAR_GROUPS_TO_CACHE.lock().unwrap().clear();
    SIDEBAR_CHATS_CACHE.lock().unwrap().clear();
}
#[cfg(test)]
pub(super) fn sidebar_sections_outer_cache_clear() {
    SIDEBAR_SECTIONS_CACHE.lock().unwrap().clear();
}

pub(super) fn sidebar_sections_at(hub: &Arc<Hub>, p: &Value, now: u64) -> Result<Value, Value> {
    sidebar_sections_cached_at(hub, p, now).map(|e| e.value.clone())
}

pub(super) fn sidebar_sections_cached_at(hub: &Arc<Hub>, p: &Value, now: u64) -> Result<Arc<CachedSidebarSections>, Value> {
    prof!("data.sidebar.sections");
    let Some(pol) = crate::statehost::policy_for(hub) else { return Err(err("state is starting")) };
    let Some((st_sidebar_rev, st_jump_rev, _)) = pol.state_revs() else {
        return Err(err("state is starting"));
    };
    let Some((_, st_proj_usage_rev)) = pol.join_and_usage_revs() else {
        return Err(err("state is starting"));
    };
    let mut open_vec: Vec<String> = p["open"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
    open_vec.sort();
    open_vec.dedup();
    let (q, key, done) = (s(p, "query").to_string(), s(p, "page").to_string(), p["pageDone"] == true);
    let want_jump = p["jump"] == true;
    let machine = s(p, "machine").to_string();
    let mirrors = hub.mirrors();
    let here = mirrors.here();
    let mut cache_key = SidebarSectionsKey {
        store_path: hub.store.path().to_path_buf(),
        sidebar_rev: st_sidebar_rev,
        jump_rev: if want_jump { st_jump_rev } else { 0 },
        page_usage_rev: if !key.is_empty() { st_proj_usage_rev } else { 0 },
        mirrors_gen: mirrors.generation(),
        mirrors_state_gen: mirrors.state_gen(),
        mirrors_names: mirrors.names(),
        registry_fp: crate::net::registry::remote_fingerprint(&here),
        roots_gen: crate::mirror::roots_cache_gen(),
        hw_gen: crate::present::sections::hw_cache_gen(),
        machine,
        open: open_vec,
        query: q,
        page: key,
        page_done: done,
        want_jump,
    };
    let roots_due = crate::mirror::roots_cache_due();
    let hw_due = crate::present::sections::hardware_cache_due();
    let hit = {
        let mut guard = SIDEBAR_SECTIONS_CACHE.lock().unwrap();
        if let Some(idx) = guard.iter().position(|e| {
            now >= e.valid_from && now < e.valid_until && e.key == cache_key
        }) {
            let last = guard.len() - 1;
            if idx != last {
                let entry = guard.remove(idx);
                guard.push(entry);
            }
            Some(Arc::clone(&guard.last().unwrap().value))
        } else {
            None
        }
    };
    let bump_on_warm = {
        let h = Arc::downgrade(hub);
        move || { if let Some(h) = h.upgrade() { h.bump_views(); } }
    };
    if let Some(cached) = hit {
        #[cfg(test)]
        SIDEBAR_SECTIONS_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if roots_due || hw_due {
            if let Some(all_roots) = pol.with_state(|st| {
                st.projects.values().filter(|p| !p.removed && !p.root.is_empty()).map(|p| p.root.clone()).collect::<Vec<_>>()
            }) {
                if !all_roots.is_empty() {
                    if roots_due && hw_due {
                        crate::mirror::warm_project_roots_async_then(all_roots.clone(), bump_on_warm.clone());
                        crate::present::sections::warm_hardware_cache_async_then(all_roots, bump_on_warm);
                    } else if roots_due {
                        crate::mirror::warm_project_roots_async_then(all_roots, bump_on_warm);
                    } else {
                        crate::present::sections::warm_hardware_cache_async_then(all_roots, bump_on_warm);
                    }
                }
            }
        }
        return Ok(cached);
    }
    let _nb_roots = crate::mirror::NonblockingRootsGuard::enter();
    let _nb_hw = crate::present::sections::NonblockingHwGuard::enter();
    let open: std::collections::HashSet<String> = cache_key.open.iter().cloned().collect();
    let jump_key = if want_jump {
        Some(SidebarJumpKey {
            store_path: cache_key.store_path.clone(),
            jump_rev: st_jump_rev,
            mirrors_gen: cache_key.mirrors_gen,
            mirrors_state_gen: cache_key.mirrors_state_gen,
            mirrors_names: cache_key.mirrors_names.clone(),
            registry_fp: cache_key.registry_fp,
            roots_gen: cache_key.roots_gen,
            hw_gen: cache_key.hw_gen,
            machine: cache_key.machine.clone(),
        })
    } else {
        None
    };
    let cached_jump_hit: Option<(Arc<Value>, u64)> = jump_key.as_ref().and_then(|jk| {
        let mut guard = SIDEBAR_JUMP_CACHE.lock().unwrap();
        if let Some(idx) = guard.iter().position(|e| now >= e.valid_from && now < e.valid_until && e.key == *jk) {
            let last = guard.len() - 1;
            if idx != last {
                let entry = guard.remove(idx);
                guard.push(entry);
            }
            let e = guard.last().unwrap();
            Some((Arc::clone(&e.value), e.valid_until))
        } else {
            None
        }
    });
    // the linked machines first, then the state (lockorder.rs), as the desktop's picture takes them (present/screen.rs)
    let ((sections, groups_to, tabs, chips, page_opt, jump_plan), valid_until, actual_revs, warm_plan, keep_arcs, groups_cache_key, built_chats) = mirrors.shown(|far| pol.with_state(|st| {
        let missing_roots = crate::mirror::missing_project_roots(
            st.projects.values().filter(|p| !p.removed && !p.root.is_empty()).map(|p| p.root.as_str()),
        );
        let missing_hw = crate::present::sections::missing_hardware_roots(
            st.projects.values().filter(|p| !p.removed && !p.root.is_empty()).map(|p| p.root.as_str()),
        );
        let all_roots = if roots_due || hw_due {
            st.projects.values().filter(|p| !p.removed && !p.root.is_empty()).map(|p| p.root.clone()).collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let groups_key = SidebarGroupsToKey {
            store_path: cache_key.store_path.clone(),
            projects_non_swarm_rev: st.projects_non_swarm_rev,
            groups_settings_fp: groups_settings_fp(st),
            mirrors_gen: cache_key.mirrors_gen,
            mirrors_state_gen: cache_key.mirrors_state_gen,
            mirrors_names: cache_key.mirrors_names.clone(),
            registry_fp: cache_key.registry_fp,
            roots_gen: cache_key.roots_gen,
            hw_gen: cache_key.hw_gen,
        };
        let cached_groups_hit: Option<Value> = {
            let mut guard = SIDEBAR_GROUPS_TO_CACHE.lock().unwrap();
            if let Some(idx) = guard.iter().position(|e| e.key == groups_key) {
                let last = guard.len() - 1;
                if idx != last {
                    let entry = guard.remove(idx);
                    guard.push(entry);
                }
                #[cfg(test)]
                SIDEBAR_GROUPS_TO_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Some((*guard.last().unwrap().value).clone())
            } else {
                None
            }
        };
        let chats_key = if cache_key.query.is_empty() {
            Some(SidebarChatsKey {
                store_path: cache_key.store_path.clone(),
                chats_rev: st.chats_rev,
                projects_non_swarm_rev: st.projects_non_swarm_rev,
            })
        } else {
            None
        };
        let (parts, valid_until, keep_arcs, groups_cache_key, built_chats) = {
            let pick = machines::pick_of(&cache_key.machine, far);
            let cached_chats_hit: Option<Value> = if pick.is_empty() {
                chats_key.as_ref().and_then(|ck| {
                    let mut guard = SIDEBAR_CHATS_CACHE.lock().unwrap();
                    if let Some(idx) = guard.iter().position(|e| now >= e.valid_from && now < e.valid_until && e.key == *ck) {
                        let last = guard.len() - 1;
                        if idx != last {
                            let entry = guard.remove(idx);
                            guard.push(entry);
                        }
                        #[cfg(test)]
                        SIDEBAR_CHATS_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        Some((*guard.last().unwrap().value).clone())
                    } else {
                        None
                    }
                })
            } else {
                None
            };
            let marks = mirrors.marks(far.iter().map(|(n, _)| n.as_str()).chain([here.as_str()]));
            let none = HashMap::new();
            let empty_rows = HashMap::new();
            let chips = machines::chips(far, &crate::present::screen::Unified { far: &none, marks: &marks, here: &here, rows: &empty_rows }, &pick);
            let reg = crate::net::registry::cached_arc();
            let (j_arc, cm_arc, pre_merged) = crate::present::screen::shared_join_and_merged(st, far, mirrors, &reg);
            let use_lazy = pre_merged.is_none() && pick.is_empty() && cache_key.query.is_empty();
            let mut owned_rows: Vec<crate::present::merged::MergedProject<'_>> = Vec::new();
            let mut lazy_deferred: Option<Vec<Option<usize>>> = None;
            if pre_merged.is_none() {
                if use_lazy {
                    let (r, d) = cm_arc.hydrate_lazy_all(st, far);
                    owned_rows = r;
                    lazy_deferred = Some(d);
                } else {
                    owned_rows = cm_arc.hydrate(st, far);
                }
            }
            let c = crate::present::sections::Ctx { hub: "", now, query: &cache_key.query, open: &open, selected: "" };
            let page_req = (!cache_key.page.is_empty()).then_some((cache_key.page.as_str(), done));
            let reuse_jump = cached_jump_hit.as_ref().filter(|_| st.jump_rev == st_jump_rev);
            let groups_was_cached = cached_groups_hit.is_some();
            let (sections, jump, groups_to, built_chats_val, page_opt) = if pick.is_empty() {
                if let Some(ref def) = lazy_deferred {
                    crate::present::sections::build_and_jump_cached_with_page_lazy_far(
                        st,
                        far,
                        &mut owned_rows,
                        crate::present::sections::LazySource { cm: &cm_arc, deferred: def },
                        &Value::Null,
                        &c,
                        if !want_jump || reuse_jump.is_some() { Some(Value::Null) } else { None },
                        cached_groups_hit,
                        cached_chats_hit,
                        page_req,
                    )
                } else {
                    let rows: &[crate::present::merged::MergedProject<'_>] = pre_merged.as_deref().unwrap_or(&owned_rows);
                    crate::present::sections::build_and_jump_cached_with_page(
                        st,
                        rows,
                        &Value::Null,
                        &c,
                        if !want_jump || reuse_jump.is_some() { Some(Value::Null) } else { None },
                        cached_groups_hit,
                        cached_chats_hit,
                        page_req,
                    )
                }
            } else {
                let rows: &[crate::present::merged::MergedProject<'_>] = pre_merged.as_deref().unwrap_or(&owned_rows);
                // one machine picked (`machine`, as projects.list takes it): skip building discarded unpicked sections
                let sections = crate::present::sections::build_picked(st, rows, &Value::Null, &c, &pick);
                let groups_to = cached_groups_hit.unwrap_or_else(|| crate::present::sections::move_targets(st, rows));
                let jump = if want_jump && reuse_jump.is_none() { crate::present::sections::jump(st, rows, &c) } else { Value::Null };
                let page_opt = page_req.map(|(pk, pd)| crate::present::sections::page(st, rows, pk, &c, pd));
                (sections, jump, groups_to, None, page_opt)
            };
            let rows: &[crate::present::merged::MergedProject<'_>] = pre_merged.as_deref().unwrap_or(&owned_rows);
            let groups_cache_key = (!groups_was_cached).then_some(groups_key);
            let built_chats = match (chats_key, built_chats_val) {
                (Some(ck), Some(bc)) => {
                    let mut c_vu = u64::MAX;
                    for cid in st.pebble.project_threads(crate::sidebar::CHATS).into_iter().flatten() {
                        if let Some(t) = st.threads.get(cid) {
                            c_vu = c_vu.min(ago_next_change_s(now, t.activity));
                        }
                        if let Some(&u) = st.snooze_until.get(cid) {
                            if u > now { c_vu = c_vu.min(u); }
                        }
                    }
                    (c_vu > now).then(|| (ck, Arc::new(bc), c_vu))
                }
                _ => None,
            };
            // the sidebar's tabs (in the person's saved order, defaulting to Focus, Projects, Crew) with their counts, as the window's `sideTabs`
            let tabs = crate::present::sections::tabs_for(st, &sections, 0);
            // Defer `Value::clone` of `groups_to` / `jump` and final JSON assembly until after `state.read` is dropped.
            let mut jump_vu = u64::MAX;
            let jump_plan: Option<(Option<Value>, u64)> = if want_jump {
                if let Some((_, vu)) = reuse_jump {
                    jump_vu = *vu;
                    Some((None, *vu))
                } else {
                    jump_vu = crate::present::sections::jump_valid_until(rows, now);
                    Some((Some(jump), jump_vu))
                }
            } else {
                None
            };
            let mut valid_until = crate::present::screen::sections_valid_until(st, far, &reg, &sections, page_opt.as_ref(), now);
            if want_jump {
                valid_until = valid_until.min(jump_vu);
            }
            ((sections, groups_to, tabs, chips, page_opt, jump_plan), valid_until, (j_arc, cm_arc, reg), groups_cache_key, built_chats)
        };
        (parts, valid_until, (st.sidebar_rev, st.jump_rev, st.proj_usage_rev), (missing_roots, missing_hw, all_roots), keep_arcs, groups_cache_key, built_chats)
    })).ok_or_else(|| err("state is starting"))?;
    // Assemble final response and clone cached `groupsTo` / `jump` values off `state.read`.
    let built_groups_to = groups_cache_key.map(|gk| (gk, Arc::new(groups_to.clone())));
    let mut v = json!({"sections": sections, "groupsTo": groups_to, "tabs": tabs, "machines": chips});
    let mut built_jump: Option<(Arc<Value>, u64)> = None;
    if let Some((fresh_jump, j_vu)) = jump_plan {
        if let Some(jump_val) = fresh_jump {
            if j_vu > now {
                built_jump = Some((Arc::new(jump_val.clone()), j_vu));
            }
            v["jump"] = jump_val;
        } else if let Some((j_arc_hit, _)) = cached_jump_hit {
            v["jump"] = (*j_arc_hit).clone();
        }
    }
    if let Some(page_val) = page_opt { v["page"] = page_val; }
    // (the keys keep the mirrors' `state_gen` from before the build: a mirror replaced since would else pass this old list for the new one)
    #[cfg(test)] crate::mirror::at(&format!("sections {}", hub.cfg.home.display()));
    if let (Some(mut jk), Some((arc_j, j_vu))) = (jump_key, built_jump) {
        let here_after = mirrors.here();
        jk.jump_rev = actual_revs.1;
        jk.mirrors_gen = mirrors.generation();
        jk.registry_fp = crate::net::registry::remote_fingerprint(&here_after);
        jk.roots_gen = crate::mirror::roots_cache_gen();
        jk.hw_gen = crate::present::sections::hw_cache_gen();
        let mut guard = SIDEBAR_JUMP_CACHE.lock().unwrap();
        if let Some(idx) = guard.iter().position(|e| e.key == jk) {
            guard.remove(idx);
        } else if guard.len() >= SIDEBAR_JUMP_CACHE_CAP {
            guard.remove(0);
        }
        guard.push(SidebarJumpEntry { key: jk, valid_from: now, valid_until: j_vu, value: arc_j });
    }
    if let Some((mut gk, arc_g)) = built_groups_to {
        let here_after = mirrors.here();
        gk.mirrors_gen = mirrors.generation();
        gk.registry_fp = crate::net::registry::remote_fingerprint(&here_after);
        gk.roots_gen = crate::mirror::roots_cache_gen();
        gk.hw_gen = crate::present::sections::hw_cache_gen();
        let mut guard = SIDEBAR_GROUPS_TO_CACHE.lock().unwrap();
        if let Some(idx) = guard.iter().position(|e| e.key == gk) {
            guard.remove(idx);
        } else if guard.len() >= SIDEBAR_GROUPS_TO_CACHE_CAP {
            guard.remove(0);
        }
        guard.push(SidebarGroupsToEntry { key: gk, value: arc_g });
    }
    if let Some((ck, arc_c, c_vu)) = built_chats {
        let mut guard = SIDEBAR_CHATS_CACHE.lock().unwrap();
        if let Some(idx) = guard.iter().position(|e| e.key == ck) {
            guard.remove(idx);
        } else if guard.len() >= SIDEBAR_CHATS_CACHE_CAP {
            guard.remove(0);
        }
        guard.push(SidebarChatsEntry { key: ck, valid_from: now, valid_until: c_vu, value: arc_c });
    }
    let (missing_roots, missing_hw, all_roots) = warm_plan;
    if !missing_roots.is_empty() {
        crate::mirror::warm_missing_roots_async_then(missing_roots, bump_on_warm.clone());
    }
    if !missing_hw.is_empty() {
        crate::present::sections::warm_missing_hardware_async_then(missing_hw, bump_on_warm.clone());
    }
    if !all_roots.is_empty() {
        if roots_due && hw_due {
            crate::mirror::warm_project_roots_async_then(all_roots.clone(), bump_on_warm.clone());
            crate::present::sections::warm_hardware_cache_async_then(all_roots, bump_on_warm);
        } else if roots_due {
            crate::mirror::warm_project_roots_async_then(all_roots, bump_on_warm);
        } else {
            crate::present::sections::warm_hardware_cache_async_then(all_roots, bump_on_warm);
        }
    }
    let (j_arc, cm_arc, reg_arc) = keep_arcs;
    crate::present::screen::drop_arc_off_thread(Some(j_arc));
    crate::present::screen::drop_arc_off_thread(Some(cm_arc));
    crate::present::screen::drop_arc_off_thread(Some(reg_arc));
    let arc_v = Arc::new(CachedSidebarSections::new(v));
    if valid_until > now {
        let here_after = mirrors.here();
        cache_key.sidebar_rev = actual_revs.0;
        cache_key.jump_rev = if want_jump { actual_revs.1 } else { 0 };
        cache_key.page_usage_rev = if !cache_key.page.is_empty() { actual_revs.2 } else { 0 };
        cache_key.mirrors_gen = mirrors.generation();
        cache_key.registry_fp = crate::net::registry::remote_fingerprint(&here_after);
        cache_key.roots_gen = crate::mirror::roots_cache_gen();
        cache_key.hw_gen = crate::present::sections::hw_cache_gen();
        let mut guard = SIDEBAR_SECTIONS_CACHE.lock().unwrap();
        if let Some(idx) = guard.iter().position(|e| e.key == cache_key) {
            guard.remove(idx);
        } else if guard.len() >= SIDEBAR_SECTIONS_CACHE_CAP {
            guard.remove(0);
        }
        guard.push(SidebarSectionsEntry {
            key: cache_key,
            valid_from: now,
            valid_until,
            value: Arc::clone(&arc_v),
        });
    }
    Ok(arc_v)
}

/// The approval level of a new thread whose request from a phone or a browser names none. "": none is set, so it keeps what the hub's own `thread.create`
/// leaves every thread, the desktop's too (no ModesSet: full access). Approvals stay on for someone whose organization does not let them run a shell or
/// change files on this hub.
fn new_thread_runtime(hub: &Hub) -> &'static str {
    use crate::enterprise::policy::{state_for, Capability::*};
    let org = state_for(&hub.cfg.home);
    if [ToolsShellExec, ToolsFilesWrite, ToolsFilesDelete].into_iter().any(|c| org.check_capability(c).is_err()) { "approval-required" } else { "" }
}
async fn call_core(hub: &Arc<Hub>, c: &mut Conn, m: &str, p: &Value, is_browser: bool) -> Result<Value, Value> {
    match m {
        "projects.list" => {
            prof!("data.projects.list");
            // machines just linked whose origins are not known yet are asked first (all at once, 3 s in all), so their copies are in the merged rows of this answer
            crate::mirror::ask_unknown(hub).await;
            let local_rows = local_project_rows_cached(hub, None).await;
            let (items, chips) = with_far(hub, s(p, "machine"), |far, un, pick| (machines::pick_rows(merged_rows_from_local(&local_rows, far, un), pick), machines::chips(far, un, pick)));
            let (projects, next) = page_of(items, limit_of(p, 50, 200), s(p, "before")); Ok(json!({"projects":projects,"next":next,"machines":chips})) }
        // the sidebar's sections (docs/ALWAYS-ON.md section 8, present/sections.rs), the same the window draws: Needs you, Pinned, Active, the groups, Quiet;
        // `open` the folds opened ("sec:quiet", "sec:group:<gid>"), `query` the search, `page` a project's key for its page ("pageDone": its Done open).
        // Thread ids are this hub's (a linked machine's `<link>~<id>`); a row whose machine is off has `off` and no `nav`.
        "sidebar.sections" => sidebar_sections_at(hub, p, crate::hub::now_ms() / 1000),
        // a sidebar section's press: pin a project (`project-pin` <key>), fold or unfold its threads (`project-fold` <key>), archive it (`project-archive` <key>, again to unarchive), hide another machine's thread here (`thread-hide` <id>), name a group (`group-rename` "<gid>\u{1f}<name>"), move a project (`group-move` "<key>\u{1f}<gid>")
        "sidebar.act" => {
            let (a, v) = (s(p, "action"), s(p, "value"));
            // a thread row's snooze or wake, by the row's own value (sections.rs `snooze` and `wake`: "<thread>|1h", "|tomorrow", "|1w", "|off"; the window's
            // carries its hub first, "<hub>|<thread>|<span>"): the thread's snooze, as the desktop's `row-snooze` sends it
            if a == "row-snooze" {
                let mut parts = v.rsplit('|'); let (span, th) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                if th.is_empty() || !matches!(span, "1h" | "tomorrow" | "1w" | "off") { return Err(err("value: <thread>|1h, tomorrow, 1w or off")) }
                if !hub.model().await.threads.get(th).map_or(false, |t| !t.deleted) { return Err(err("unknown thread")) }
                rpc(hub, c, "thread.snooze", json!({"thread":th,"for":span})).await?;
                return Ok(json!({}))
            }
            // Unread's Mark all as read
            if a == crate::present::sections::MARK_ALL_READ { return rpc(hub, c, "push.mark_all_read", json!({})).await.map(|r| r["result"].clone()) }
            if a == "row-move-project" {
                let (raw_th, proj) = v.split_once('\u{1f}').unwrap_or(("", ""));
                let th = raw_th.rsplit('|').next().unwrap_or(raw_th);
                if th.is_empty() || proj.is_empty() { return Err(err("value: <thread>\u{1f}<project>")) }
                rpc(hub, c, "thread.move_project", json!({"thread":th,"project":proj})).await?;
                return Ok(json!({}))
            }
            if a == "row-move-machine" {
                let (raw_th, to) = v.split_once('\u{1f}').unwrap_or(("", ""));
                let th = raw_th.rsplit('|').next().unwrap_or(raw_th);
                if th.is_empty() || to.is_empty() { return Err(err("value: <thread>\u{1f}<machine>")) }
                let r = rpc(hub, c, "thread.move_machine", json!({"source":th,"to":to,"queue_if_away":true})).await?;
                return Ok(r["result"].clone())
            }
            // `project-page` <key>: the person opened a project's page on this client, a visit (the bench orders by it; at most one write in ten minutes)
            if !matches!(a, "project-pin" | "project-fold" | "thread-hide" | "swarm-settle" | "group-rename" | "group-move" | "project-archive" | "project-wait" | "projects-settle" | "projects-unsettle" | "project-page" | "recent-read-all" | "tabs-order" | "pane-fold" | "pane-size" | "folder-new" | "folder-rename" | "folder-delete" | "folder-fold" | "thread-file") { return Err(err("no such action")) }
            side_act(hub, c, a, v, "unknown project or group").await.map(|()| json!({}))
        }
        "threads.list" => {
            prof!("data.threads.list");
            let at = hub.setting("home.at").await.unwrap_or_default(); let farv = hub.far();
            // the old copy of a thread the home took to another machine (the uberbot's, a bot's) is not listed: that machine's is (net/homemove.rs)
            let moved = |id: &str, project: &str| crate::net::homemove::moved_thread(&at, id, Some(project), &|x| farv.as_ref().map_or(false, |f| f.has(x))).is_some();
            let (proj, arch) = (s(p, "project"), p["archived"] == true);
            // `settled`: true is only the Settled shelf (newest settle first), false only the rest (newest activity first); left out, both, as before
            let want = p.get("settled").and_then(Value::as_bool);
            let lim = limit_of(p, 50, 200);
            // Filter local threads in ONE state.read pass BEFORE entering `with_far` (never per-thread state.read inside `mirrors.shown`).
            // When `proj` is non-empty and this hub's policy state is booted, use `st.pebble.project_threads(proj)` directly instead of scanning all threads.
            let local_keyed: Vec<(u64, String)> = if !proj.is_empty() {
                if let Some(keyed) = crate::statehost::policy_of(hub).and_then(|pol| pol.with_state(|st| {
                    let mut out = Vec::new();
                    for id in st.pebble.project_threads(proj).into_iter().flatten() {
                        let Some(t) = st.threads.get(id) else { continue };
                        if t.deleted || t.archived != arch || t.project == crate::sidebar::SCRATCH || crate::state::is_mail_run_id(id) || moved(id, &t.project) || st.run_hidden(id) {
                            continue;
                        }
                        let (_, settled, settled_at) = shelf_flags(t);
                        if want.map_or(false, |w| w != settled) { continue }
                        out.push((if want == Some(true) { settled_at } else { ms(t.activity.max(t.created)) }, id.clone()));
                    }
                    out
                })) {
                    keyed
                } else {
                    let local_raw: Vec<(String, u64)> = {
                        let g = hub.model().await;
                        g.threads.iter()
                            .filter(|(i, t)| !t.deleted && t.archived == arch && t.project == proj && t.project != crate::sidebar::SCRATCH && !crate::state::is_mail_run_id(i) && !moved(i, &t.project))
                            .map(|(i, t)| (i.clone(), ms(t.activity.max(t.created))))
                            .collect()
                    };
                    crate::statehost::policy_for(hub).and_then(|pol| pol.with_state(|st| {
                        local_raw.iter().filter(|(i, _)| !st.run_hidden(i)).filter_map(|(i, act_ms)| {
                            let (_, settled, settled_at) = st.threads.get(i).map(shelf_flags).unwrap_or((false, false, 0));
                            if want.map_or(false, |w| w != settled) { return None }
                            Some((if want == Some(true) { settled_at } else { *act_ms }, i.clone()))
                        }).collect::<Vec<_>>()
                    })).unwrap_or_else(|| {
                        local_raw.into_iter().filter_map(|(i, act_ms)| {
                            if want == Some(true) { return None }
                            Some((act_ms, i))
                        }).collect()
                    })
                }
            } else if let Some(keyed) = crate::statehost::policy_of(hub).and_then(|pol| pol.with_state(|st| {
                let mut out = Vec::new();
                for (id, t) in &st.threads {
                    if t.deleted || t.archived != arch || t.project == crate::sidebar::SCRATCH || crate::state::is_mail_run_id(id) || moved(id, &t.project) || st.run_hidden(id) {
                        continue;
                    }
                    let (_, settled, settled_at) = shelf_flags(t);
                    if want.map_or(false, |w| w != settled) { continue }
                    out.push((if want == Some(true) { settled_at } else { ms(t.activity.max(t.created)) }, id.clone()));
                }
                out
            })) {
                keyed
            } else {
                let local_raw: Vec<(String, u64)> = {
                    let g = hub.model().await;
                    g.threads.iter()
                        .filter(|(i, t)| !t.deleted && t.archived == arch && t.project != crate::sidebar::SCRATCH && !crate::state::is_mail_run_id(i) && !moved(i, &t.project))
                        .map(|(i, t)| (i.clone(), ms(t.activity.max(t.created))))
                        .collect()
                };
                crate::statehost::policy_for(hub).and_then(|pol| pol.with_state(|st| {
                    local_raw.iter().filter(|(i, _)| !st.run_hidden(i)).filter_map(|(i, act_ms)| {
                        let (_, settled, settled_at) = st.threads.get(i).map(shelf_flags).unwrap_or((false, false, 0));
                        if want.map_or(false, |w| w != settled) { return None }
                        Some((if want == Some(true) { settled_at } else { *act_ms }, i.clone()))
                    }).collect::<Vec<_>>()
                })).unwrap_or_else(|| {
                    local_raw.into_iter().filter_map(|(i, act_ms)| {
                        if want == Some(true) { return None }
                        Some((act_ms, i))
                    }).collect()
                })
            };
            // the linked machines' threads are listed with this hub's, newest first across machines (`machine`: "" every machine, "@here", or one machine's name)
            let (mut keyed, join, chips) = with_far(hub, s(p, "machine"), |far, un, pick| {
                let mut keyed: Vec<(u64, String)> = if machines::here_on(pick) { local_keyed } else { vec![] };
                keyed.extend(machines::thread_keys(far, pick, un.far, proj, arch, want));
                (keyed, un.far.clone(), machines::chips(far, un, pick))
            });
            if let Some((a, i)) = s(p, "before").split_once(':') { if let Ok(a) = a.parse::<u64>() { keyed.retain(|x| x.0 < a || (x.0 == a && x.1.as_str() > i)) } }
            let more = select_top_k_threads(&mut keyed, lim);
            // only the page's threads are built in full (the preview reads the log outside the model lock)
            let page_ids: Vec<String> = keyed.iter().map(|(_, i)| i.clone()).collect();
            let cached_previews = ThreadSnap::snapshot_previews(hub.store.path(), page_ids.iter().map(String::as_str));
            let mut snaps = { let g = hub.model().await; ThreadSnap::capture_many_with_previews(&g, page_ids.iter().map(String::as_str), &cached_previews) };
            previews::fill(hub, &mut snaps).await;
            let asks = open_ask_counts(hub);
            let mut built = thread_rows_batch_from_snaps(hub, &snaps, &page_ids, &asks, &join);
            let mut items = vec![];
            for (at, i) in &keyed { if let Some(v) = built.remove(i) { items.push((*at, i.clone(), v)) } }
            let next = if more { keyed.last().map(|x| json!(format!("{}:{}", x.0, x.1))).unwrap_or(Value::Null) } else { Value::Null };
            Ok(json!({"threads":items.into_iter().map(|x| x.2).collect::<Vec<_>>(),"next":next,"machines":chips})) }
        "thread.entries" => entries_back(hub, p).await,
        "link.resolve" => link::resolve(hub, p).await,
        // a buy thread's Order card (present/thread.rs `order_json`, what the desktop draws), null for any other thread; the app asks again on each push for the thread
        "thread.order" => { let th = s(p, "thread"); if th.is_empty() { return Err(err("thread")) }
            let o = crate::statehost::policies().and_then(|q| q.with_state(|st| crate::present::thread::order_json(st, th, st.threads.get(th).map_or(false, |t| t.turn == crate::state::Turn::Running)))).unwrap_or(Value::Null);
            Ok(json!({"order":o})) }
        // #1305: the review bar (agents/review_mode.rs `bar`, what the desktop draws over the message box), null while the thread is no review; with `on`
        // (true/false), the person's press first: the hub's own `thread.review {thread, on}` (logged, the running turn's guard switched, the agent told)
        "thread.review" => { let th = s(p, "thread"); if th.is_empty() { return Err(err("thread")) }
            if let Some(on) = p.get("on").and_then(Value::as_bool) { rpc(hub, c, "thread.review", json!({"thread":th,"on":on})).await?; }
            let v = hub.setting(&crate::agents::review_mode::review_key(th)).await.unwrap_or_default();
            Ok(json!({"review":crate::agents::review_mode::bar(&v)})) }
        "dirs.list" => dirs(p),
        // Clone from git (commands/clone): the clone runs on this hub's machine; its progress comes as `{"t":"d","k":"clone"}`
        m if m.starts_with("clone.") => crate::commands::clone::call(hub, m, p).await.map_err(err),
        "project.move" => {
            let project = s(p, "project");
            if matches!(project, "" | "scratch" | "chats") || project.contains('~') { return Err(err("Choose an existing project.")) }
            let r = rpc(hub, c, "project.move", json!({"project":project, "path":s(p, "path")})).await?;
            Ok(r.get("result").cloned().unwrap_or_else(|| json!({})))
        }
        "project.add" => {
            let path = s(p, "path"); if path.is_empty() { return Err(err("path")) }
            let clean = crate::commands::fs::win_path(path);
            // the phone opens its New thread screen next and makes the first thread from it: no empty starter thread (desktop's + keeps one)
            rpc(hub, c, "project.add", json!({"path":path, "starter": false})).await?;
            let clean_bg = clean.clone();
            let want = tokio::task::spawn_blocking(move || crate::plat::fs::canonicalize(&clean_bg).map(|x| x.to_string_lossy().into_owned()).unwrap_or(clean_bg)).await.unwrap_or_else(|_| clean.clone());
            for _ in 0..40 {
                let found = {
                    let g = hub.model().await;
                    crate::files::threadpath::root_at(g.projects.iter().filter(|(_, x)| !x.removed).map(|(id, x)| (id, x.root.as_str())), &[&want, &clean, path], cfg!(windows)).map(|id| (id.clone(), capture_projects(&g)))
                };
                if let Some((id, projs)) = found {
                    if let Some(v) = project_json_from_snap(&projs, &id, &HashMap::new()) { return Ok(json!({"project":v})) }
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(err("the project was not added"))
        }
        "thread.create" => {
            let project = s(p, "project"); if project.is_empty() { return Err(err("project")) }
            if project == crate::sidebar::SCRATCH { return Err(err(SCRATCH_CLOSED)) }
            // the first message's pictures (a phone's New thread with Attach or Draw), sent with it as a reply's are
            let atts = p.get("attachments").filter(|a| a.as_array().map_or(false, |x| !x.is_empty())).cloned().unwrap_or(Value::Null);
            let has_text = !s(p, "text").trim().is_empty() || !atts.is_null();
            let far_proj = machines::is_far(project);
            if far_proj && !atts.is_null() { return Err(err(crate::files::attach::IMAGES_HERE)) }
            if has_text && !far_proj {
                if let Some(why) = crate::settings::provider_notice::send_guard(hub).await {
                    return Err(no_provider_err(why));
                }
            }
            // before there is a thread: a word `thread.modes` does not know would be full access
            if !matches!(s(p, "runtime"), "" | "approval-required" | "auto-accept-edits" | "auto" | "full-access") { return Err(err("runtime: approval-required, auto-accept-edits, auto or full-access")) }
            // like the desktop's +: the env follows the thread.env setting (auto: a worktree in a git project) unless the phone names one
            let mut q = json!({"project":project});
            if has_text && far_proj { q["preflightSend"] = json!(true); }
            if !s(p, "env").is_empty() { if !matches!(s(p, "env"), "auto" | "worktree" | "local") { return Err(err("env: auto, worktree or local")) } q["env"] = p["env"].clone() }
            for k in ["title", "provider"] { if !s(p, k).is_empty() { q[k] = p[k].clone() } }
            if p["model"].is_string() { q["model"] = p["model"].clone() } // "" is the picker's own "default", not the model set in Settings
            if project == crate::sidebar::CHATS && s(p, "title").is_empty() { q["title"] = json!("New chat"); }
            // the same clientId again (the answer was lost and Start pressed once more) is the thread already made, whatever else changed; its first
            // message has that id too. One at a time, as a message's is.
            let client_id = Some(s(p, "clientId")).filter(|x| safe_id(x)).unwrap_or("");
            let _alone = if client_id.is_empty() { None } else { Some(alone(sent_key(hub, "", client_id)).await) };
            if !client_id.is_empty() {
                let key = client_key(client_id);
                // made here before, and now meant for a project of another machine: still that thread
                if far_proj { if let Some(t) = hub.model().await.threads.get(&format!("tp-{key}")).filter(|t| !t.deleted) { q["project"] = json!(t.project) } }
                q["clientKey"] = json!(key);
            }
            let r = rpc(hub, c, "thread.create", q).await?;
            let id = r["thread"].as_str().unwrap_or("").to_string(); if id.is_empty() { return Err(err("no thread was made")) }
            let far = machines::is_far(&id);
            // the approval level: the one named (`runtime`), else `new_thread_runtime`. `permission` chooses nothing: every phone app before Jan 2027 sent
            // "ask", whatever its person wanted
            let runtime = if s(p, "runtime").is_empty() { new_thread_runtime(hub) } else { s(p, "runtime") };
            // known: the answer says the text its first message has (`text`), so the phone can keep words changed since. Of a thread on another machine
            // that is not known here: nothing is sent and `text` is empty, so the words stay with the person.
            let again = r["again"] == true;
            let first = if again && !far { stored_entry(hub, &id, client_id).await } else { None };
            // it began already: what was chosen since stands
            let began = first.is_some() || (again && far);
            let mut stands = again.then(|| first.as_ref().map_or("", |e| s(e, "text")).to_string());
            // what fails from here on names the thread, which is there; its first message was not sent
            let made = |mut e: Value| {
                if !e.is_object() { e = json!({"message": e.as_str().map(str::to_string).unwrap_or_else(|| e.to_string())}); }
                e["thread"] = json!(id); e
            };
            if !began {
                if !runtime.is_empty() { rpc(hub, c, "thread.modes", json!({"thread":id,"runtime":runtime})).await.map_err(made)?; }
                if !s(p, "effort").is_empty() { rpc(hub, c, "thread.effort", json!({"thread":id,"effort":s(p, "effort")})).await.map_err(made)?; }
                if !s(p, "speed").is_empty() { rpc(hub, c, "thread.speed", json!({"thread":id,"speed":s(p, "speed")})).await.map_err(made)?; }
            }
            // (a thread just made on a linked machine is not in the mirror yet: its first message goes straight there)
            if has_text && !began {
                let sent = if far {
                    let msg = if client_id.is_empty() { format!("m{}-{}", now_ms(), hub.fresh_client()) } else { client_id.to_string() };
                    rpc(hub, c, "turn.start", json!({"thread":id,"text":s(p, "text"),"msg":msg})).await.map(|_| ())
                } else {
                    send_message(hub, c, &id, s(p, "text"), client_id, &atts, &Value::Null, &Value::Null).await.map(|_| ())
                };
                if let Err(e) = sent { return Err(made(e)) }
                if again { stands = Some(s(p, "text").to_string()) } // (made by an earlier try that ended before its message: this one sent it)
            }
            let answer = |thread: Value| { let mut a = json!({"thread":thread}); if let Some(t) = &stands { a["text"] = json!(t) } a };
            let snap = { let g = hub.model().await; ThreadSnap::capture(hub.store.path(), &g, &id) };
            let asks = open_ask_counts(hub);
            if far { return Ok(answer(far_made_from_snap(hub, snap.as_ref(), &id, project, s(p, "title")))) }
            snap.map(|s| answer(thread_json_from_snap(hub, &id, &s, &asks))).ok_or_else(|| err("no thread was made"))
        }
        "message.send" => Ok(json!({"entry":send_message(hub, c, s(p, "thread"), s(p, "text"), s(p, "clientId"), p.get("attachments").unwrap_or(&Value::Null), p.get("voice").unwrap_or(&Value::Null), p.get("replyTo").unwrap_or(&Value::Null)).await?})),
        "attachment.get" => attachment_get(hub, p),
        "message.image" => message_image(hub, p).await,
        "ask.answer" => {
            if p.get("quick").is_some() {
                let root=thread_root(&*hub.model().await,s(p,"thread"));
                let expected=quick_approval(hub,&root,s(p,"thread"),s(p,"ask"));
                if expected.as_deref()!=Some(s(p,"quick")) || !matches!(s(p,"answer"),"accept"|"decline") {
                    return Err(err("Open the thread to review this request"))
                }
            }
            rpc(hub, c, "ask.answer", json!({"id":s(p, "ask"),"answer":s(p, "answer")})).await?; Ok(json!({})) }
        // the same answer every client gets (its `result`, not the reply around it); the phones draw it
        // a phone has no Restart & install: what its Check now finds is installed once no turn runs. A client that draws `buttons` says `ask`
        "update.status" | "update.check" | "app.update" | "update.now" | "update.cancel" | "update.later" => Ok(rpc(hub, c, m, json!({"install": m == "update.check" && p["ask"] != true})).await?["result"].clone()),
        "fleet.update.status" | "fleet.update.start" | "fleet.update.cancel" | "fleet.update.settings" => Ok(rpc(hub, c, m, p.clone()).await?["result"].clone()),
        "hub.offer.take" | "hub.offer.done" | "home.move.dismiss" => Ok(rpc(hub, c, m, p.clone()).await?["result"].clone()),
        // the bot's presence and a press on it (net/presence.rs): a stale press answers `{stale, label_key, presence}`. And `home.move`: the phones'
        // Move here sent it and the data socket did not know the method, so the button did nothing (a browser is refused both: data/webpolicy.rs)
        "presence.get" | "presence.act" | "home.move" => Ok(rpc(hub, c, m, p.clone()).await?["result"].clone()),
        // what the hub hands a client to draw by key, and the presses on it (present/fleet.rs, bot_tasks.rs, mem_conflict.rs, prompts.rs): a remote
        // job's rows, the approval cards and the grants they leave, a memory edited on two machines, the second-machine prompt
        "bot.tasks.get" | "bot.tasks.act" | "approval.cards.get" | "approval.cards.act" | "approval.grants.get" | "approval.grants.revoke"
        | "bot.memory.conflicts" | "bot.memory.resolve" | "prompt.second_machine.get" | "prompt.second_machine.act"
        | "glance.get" | "push.mute" | "widgets.list" | "widgets.get" | "widgets.save" | "widgets.delete" | "widgets.act"
        | "focus.get" | "focus.decision.act" | "focus.radar.act" | "focus.brief.generate" | "focus.overnight.launch" | "focus.pillar.save" | "focus.setting.set" => Ok(rpc(hub, c, m, p.clone()).await?["result"].clone()),
        "streamer.set" => {
            let on = p["on"].as_bool().ok_or_else(|| err("expected boolean on"))?;
            rpc(hub, c, "setting.set", json!({"key":"privacy.streamer","value":if on {"on"} else {"off"}})).await?;
            Ok(json!({"on":on}))
        }
        "update.channel" => { let ch = s(p, "channel"); if !["stable", "beta", "nightly"].contains(&ch) { return Err(err("no such channel")) } rpc(hub, c, "setting.set", json!({"key":"update.channel","value":ch})).await?; Ok(rpc(hub, c, "update.status", json!({})).await?["result"].clone()) }
        // Improvements: the projects of every machine a request may go to (searched on the hub) and the last one chosen, as the desktop gets them
        "improvements.projects" | "improvements.project" => Ok(rpc(hub, c, m, p.clone()).await?["result"].clone()),
        "turn.interrupt" => { rpc(hub, c, "turn.interrupt", json!({"thread":s(p, "thread")})).await?; Ok(json!({})) }
        _ => match ext::call_boxed(hub, c, m, p, is_browser).await { Some(r) => r, None => Err(err("unknown method")) },
    }
}

// ---- subscriptions ----
#[derive(Clone, PartialEq)]
enum Topic { Lists, Thread(String), Browser(String), Sub(String, String) }
/// Fingerprint of far-thread list inputs (`machines::thread_keys` + `thread_rows_batch_from_snaps`):
/// independent of `store_len`, `st.rev`, and `sidebar_rev` so local commit churn never busts it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FarThreadsFp {
    mirrors_gen: u64,
    mirrors_state_gen: u64,
    mirrors_names: Vec<(String, String)>,
    registry_fp: u64,
    roots_gen: u64,
    join_rev: Option<u64>,
}
impl FarThreadsFp {
    fn of(hub: &Hub) -> Self {
        let m = hub.mirrors();
        let here = m.here();
        let join_rev = crate::statehost::policy_for(hub)
            .and_then(|p| p.join_and_usage_revs())
            .map(|(jr, _)| jr);
        Self {
            mirrors_gen: m.generation(),
            mirrors_state_gen: m.state_gen(),
            mirrors_names: m.names(),
            registry_fp: crate::net::registry::remote_fingerprint(&here),
            roots_gen: crate::mirror::roots_cache_gen(),
            join_rev,
        }
    }
}
/// Fingerprint of merged project rows (`build_local_project_rows` + `merged_rows_from_local`):
/// depends on `FarThreadsFp` plus local `sidebar_rev` (or `store_len` only during boot fallback),
/// ignoring `ActivityLogged`, `TurnUsage`, `liveness.*`, `ProjectStateSet`, and `registry.m.<here>`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct MergedProjFp {
    far: FarThreadsFp,
    local_rev: Result<u64, usize>,
}
impl MergedProjFp {
    fn of(hub: &Hub, far: FarThreadsFp) -> Self {
        let local_rev = match crate::statehost::policy_for(hub).and_then(|p| p.state_revs()) {
            Some((sr, _, _)) => Ok(sr),
            None => Err(hub.store.len()),
        };
        Self { far, local_rev }
    }
}
/// Zero-allocation deterministic hash of a JSON `Value`.
fn hash_value(v: &Value, h: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    match v {
        Value::Null => 0u8.hash(h),
        Value::Bool(b) => { 1u8.hash(h); b.hash(h); }
        Value::Number(n) => {
            2u8.hash(h);
            if let Some(u) = n.as_u64() { 0u8.hash(h); u.hash(h); }
            else if let Some(i) = n.as_i64() { 1u8.hash(h); i.hash(h); }
            else if let Some(f) = n.as_f64() { 2u8.hash(h); f.to_bits().hash(h); }
        }
        Value::String(s) => { 3u8.hash(h); s.len().hash(h); s.hash(h); }
        Value::Array(a) => {
            4u8.hash(h);
            a.len().hash(h);
            for x in a { hash_value(x, h); }
        }
        Value::Object(m) => {
            5u8.hash(h);
            m.len().hash(h);
            for (k, val) in m {
                k.len().hash(h);
                k.hash(h);
                hash_value(val, h);
            }
        }
    }
}
/// Zero-allocation deterministic hash of a JSON `Value` for diffing `proj_seen` in `far_pushes`.
fn value_hash_u64(v: &Value) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    hash_value(v, &mut h);
    h.finish()
}
struct Fnv64(u64);
impl Fnv64 {
    #[inline]
    fn new() -> Self { Self(0xcbf29ce484222325) }
}
impl std::hash::Hasher for Fnv64 {
    #[inline]
    fn finish(&self) -> u64 { self.0 }
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= b as u64;
            self.0 = self.0.wrapping_mul(0x100000001b3);
        }
    }
}
type FarMachineRev = (u64, u64, u64, u64);

/// Exact O(1 + |live_swarm_threads| + |open_asks| + |suggest.*|) rev for a far machine's thread list in `far_pushes`.
/// Ignores unrelated `RoomPosted`, non-swarm `RoomSet`/`RoomDeleted`, and non-sidebar `SettingSet` churn that bumps `st.rev`.
fn far_machine_threads_rev(st: &crate::state::State, suggest_on: bool) -> FarMachineRev {
    use std::hash::{Hash, Hasher};
    let mut swarm_acc: u64 = 0;
    for r in st.rooms_nav.values() {
        if !r.swarm() || !r.swarm_live() { continue }
        for tid in &r.threads {
            if let Some(t) = st.threads.get(tid) {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                tid.hash(&mut h);
                t.project.hash(&mut h);
                t.deleted.hash(&mut h);
                t.archived.hash(&mut h);
                t.pinned.hash(&mut h);
                t.title.hash(&mut h);
                let turn_u8: u8 = match t.turn { crate::state::Turn::Running => 1, crate::state::Turn::Failed => 2, _ => 0 };
                turn_u8.hash(&mut h);
                t.activity.max(t.created).hash(&mut h);
                shelf_flags(t).hash(&mut h);
                swarm_acc = swarm_acc.wrapping_add(h.finish());
            }
        }
    }
    let mut ask_acc: u64 = 0;
    let mut ask_cnt: u64 = 0;
    for (aid, (th, open)) in &st.asks {
        if !*open { continue }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        aid.hash(&mut h);
        th.hash(&mut h);
        ask_acc = ask_acc.wrapping_add(h.finish());
        ask_cnt += 1;
    }
    let mut suggest_acc: u64 = 0;
    if suggest_on {
        for (k, v) in st.settings.range::<str, _>((std::ops::Bound::Included("suggest."), std::ops::Bound::Excluded("suggest/"))) {
            if v.is_empty() { continue }
            let mut h = std::collections::hash_map::DefaultHasher::new();
            k.hash(&mut h);
            v.hash(&mut h);
            if let Some(th) = k.strip_prefix("suggest.") {
                st.queue.get(th).is_some_and(|q| !q.is_empty()).hash(&mut h);
            }
            suggest_acc = suggest_acc.wrapping_add(h.finish());
        }
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    swarm_acc.hash(&mut h);
    ask_cnt.hash(&mut h);
    ask_acc.hash(&mut h);
    suggest_acc.hash(&mut h);
    (st.state_id.0, st.non_swarm_sidebar_rev, st.proj_sidebar_global_rev, h.finish())
}

#[derive(Default)]
struct Subs { far_rows: HashMap<String, (HashSet<String>, String)>, /** the predicted next prompt each open far thread was last sent with, in a push or in thread.open's own reply (present/suggest.rs) */ far_suggest: HashMap<String, String>, far_seen: Option<HashMap<String, (FarMachineRev, HashMap<String, u128>)>>, far_suggest_on: Option<bool>, proj_seen: Option<HashMap<String, u64>>, far_threads_fp: Option<FarThreadsFp>, proj_fp: Option<MergedProjFp>, local_proj_sig: Option<u64>, next: u64, subs: Vec<(u64, Topic)>, counts: HashMap<String, (u64, u64)>, terms: HashSet<String>,
    /// The web client asks for its bots before subscribing to lists, phones after.
    pending_crew: Vec<String>,
    /// `parts:1` subagent subscriptions: the parts each one's client holds (data/open.rs `sub_parts`), so a push carries only what moved
    sub_held: HashMap<u64, HashMap<String, String>>,
    /// `paras:1` thread subscriptions: the finished paragraphs each one's client holds
    live: live::Live }
impl Subs {
    /// Unlike the global phone feed, page addresses and handoff state belong
    /// only to panes that asked to watch this particular browser.
    fn browser_info(&self, info: &Value) -> Value {
        let mut part = serde_json::Map::new();
        for (_, topic) in &self.subs {
            let Topic::Browser(thread) = topic else { continue };
            for prefix in ["browser.tabs.", "drive."] {
                let key = format!("{prefix}{thread}");
                if let Some(value) = info.get(&key).filter(|v| v.is_string()) {
                    part.insert(key, value.clone());
                }
            }
        }
        Value::Object(part)
    }

    fn watches(&self, th: &str) -> bool {
        self.subs.iter().any(|(_, t)| matches!(t, Topic::Thread(id) if id == th))
    }
    fn threads(&self, th: &str) -> Vec<u64> {
        self.subs.iter().filter_map(|(i, t)| matches!(t, Topic::Thread(id) if id == th).then_some(*i)).collect()
    }
    /// the subscriptions to one subagent's view, `(sub, key)` for thread `th`; `key` None: every one of the thread's
    fn sub_views(&self, th: &str, key: Option<&str>) -> Vec<(u64, String)> { self.subs.iter().filter_map(|(i, t)| match t { Topic::Sub(x, k) if x == th && key.map_or(true, |w| w == k) => Some((*i, k.clone())), _ => None }).collect() }
    fn lists(&self) -> Vec<u64> { self.subs.iter().filter(|(_, t)| *t == Topic::Lists).map(|(i, _)| *i).collect() }
}
fn swarm_of(th: &str) -> Option<String> { crate::statehost::policies().and_then(|p| p.with_state(|st| st.swarm_of.get(th).cloned())).flatten() }
fn is_swarm(room: &str) -> bool { crate::statehost::policies().and_then(|p| p.with_state(|st| st.rooms_nav.get(room).map_or(false, |r| r.swarm()))).unwrap_or(false) }
fn d(sub: u64, k: &str, mut body: Value) -> Value { body["t"] = json!("d"); body["sub"] = json!(sub); body["k"] = json!(k); body }
/// A `sub.d` push that carries nothing new (no head, no ids, no entries): not sent.
pub(crate) fn is_empty_parts(b: &Value) -> bool { b.get("head").is_none() && b.get("ids").is_none() && b["entries"].as_array().map_or(true, Vec::is_empty) }
fn turn_word(state: &str) -> &'static str { match state { "running" => "working", "failed" => "failed", _ => "idle" } }

/// Recover a post split from its image at the batch boundary. Count back from the
/// subscriber's cursor because the current model can be many turns ahead.
async fn post_before(hub: &Hub, th: &str, id: &str, start: usize) -> Option<Value> {
    let snap = hub.model().await.own_ents_snap(th);
    let ents = snap.read();
    let end = ents.partition_point(|e| e.seq as usize <= start); // seq is one-based, start is the number of lines already read
    let rows = crate::model::Model::hydrate_tail(&hub.store, &ents[end.saturating_sub(48)..end]);
    let r = rows.iter().rev().find(|r| r.thread == th && r.kind == "msg" && r.role == "user" && r.id == id)?;
    row_entry(r, bot_chat(th))
}

/// A bot reply belongs to the turn at the subscriber's cursor. Later entries
/// can fill the entire tail while this socket is catching up.
pub(crate) async fn bot_turn_before(hub: &Hub, th: &str, start: usize) -> crate::present::thread::Turnk {
    let known = { hub.turns.lock().unwrap().get(th).copied() }.filter(|k| k.0 <= start);
    let mut n = 48;
    loop {
        let (snap, lines) = {
            let model = hub.model().await;
            let ahead = (model.lines as usize).saturating_sub(start);
            (model.tail_ents_snap(th, ahead.saturating_add(n)), model.lines as usize)
        };
        let ents = snap.resolve(); // newest first, one-based seq
        let first = ents.partition_point(|e| e.seq as usize > start);
        let since = first + ents[first..].partition_point(|e| known.is_none_or(|k| e.seq as usize > k.0));
        let whole = since < ents.len() || ents.len() < n.saturating_add(lines.saturating_sub(start)); // back to what is known, or to the thread's beginning
        let rows = crate::model::Model::hydrate_tail(&hub.store, &ents[first..since.min(first + n)]);
        let whole = whole && since <= first + n;
        if !whole && !crate::present::thread::names_turn(&rows) { n = n.saturating_mul(8); continue }
        let turn = match known.filter(|_| whole) { Some(k) => crate::present::thread::turn_from(k.1, &rows), None => crate::present::thread::turn_of(&rows) };
        let mut kept = hub.turns.lock().unwrap(); let at = start.min(lines);
        if kept.get(th).is_none_or(|k| k.0 <= at) { kept.insert(th.into(), (at, turn)); }
        return turn;
    }
}

// A connection-wide privacy change must precede content in the same batch,
// including between hello and the first subscription.
fn streamer_changed(lines: &[String]) -> bool {
    lines.iter().any(|l| l.contains("privacy.streamer") && serde_json::from_str::<Value>(l)
        .is_ok_and(|e| e["$"] == "SettingSet" && e["key"] == "privacy.streamer"))
}

/// The pushes for new log lines, for the lists and threads this connection subscribed to.
async fn deltas(hub: &Hub, start: usize, lines: &[String], subs: &mut Subs) -> Vec<Value> {
    if subs.subs.is_empty() { return vec![] }
    let lists = subs.lists();
    let mut out = vec![]; let (mut upsert, mut gone, mut projects): (Vec<String>, Vec<String>, Vec<(String, bool)>) = (vec![], vec![], vec![]);
    let (mut worked, mut locks_moved, mut bots_moved): (Vec<String>, bool, bool) = (vec![], false, false); let mut swarms: Vec<String> = vec![];
    // Bot.backend: per bot conversation, whether the turn now being written is the person's (the lines before this batch come from the model)
    let mut last_in: HashMap<String, crate::present::thread::Turnk> = HashMap::new();
    let mut viewed: Vec<(u64, String, String)> = vec![];
    let mut rowed: HashSet<String> = HashSet::new();
    let mut allowances = HashSet::new();
    for (l, seq) in lines.iter().zip(start + 1..) {
        let Ok(e) = serde_json::from_str::<Value>(l) else { continue };
        let opened = if s(&e, "$") == "AskClosed" { ask_opened(hub, s(&e, "id")) } else { None };
        let th = if matches!(s(&e, "$"), "ThreadCreated" | "ThreadRenamed" | "ThreadSettled" | "ThreadUnsettled" | "ThreadWoke" | "ThreadMerged" | "ThreadArchived" | "ThreadPinned" | "ThreadForked" | "ThreadProjectSet" | "ProviderSet" | "ModesSet" | "SessionSet" | "ThreadDeleted") { s(&e, "id") } else if let Some(o) = &opened { s(o, "thread") } else { s(&e, "thread") }.to_string();
        let mut entry: Option<Value> = None;
        if matches!(s(&e, "$"), "ThreadCreated" | "ThreadRenamed" | "ThreadSettled" | "ThreadUnsettled" | "ThreadWoke" | "ThreadSnoozed" | "ThreadArchived" | "ThreadPinned" | "ThreadDeleted" | "ThreadProjectSet" | "TurnChanged" | "PendingChanged" | "AskOpened" | "AskClosed") { rowed.insert(if th.is_empty() { s(&e, "id").to_string() } else { th.clone() }); }
        // a subagent's view moves with its own log line, and with its thread's background rows and turn
        if s(&e, "$") == "ActivityLogged" { if let Some(of) = th.strip_prefix("@sub:") { for (sub, k) in subs.sub_views(of, Some(s(&e, "tone"))) { if !viewed.contains(&(sub, of.to_string(), k.clone())) { viewed.push((sub, of.to_string(), k)) } } } }
        // what waited began a turn of its own: whose it is stands on that row, which no client shows
        if let Some(person) = e["personTurn"].as_bool().filter(|_| s(&e, "$") == "ActivityLogged" && subs.watches(&th)) { last_in.insert(th.clone(), crate::present::thread::Turnk { backend: !person, ..Default::default() }); }
        else if s(&e, "$") == "ActivityLogged" && (last_in.contains_key(&th) || (s(&e, "kind") == "steer" && subs.watches(&th) && bot_chat(&th))) {
            // (a steer's row ahead of the batch's first message belongs to an input of the batch before)
            if !last_in.contains_key(&th) { let t = bot_turn_before(hub, &th, start).await; last_in.insert(th.clone(), t); }
            if let Some(t) = last_in.get_mut(&th) { t.step("", false, s(&e, "tone"), s(&e, "kind"), ""); }
        }
        if matches!(s(&e, "$"), "WorkSet" | "TurnChanged") { for (sub, k) in subs.sub_views(&th, None) { if !viewed.contains(&(sub, th.clone(), k.clone())) { viewed.push((sub, th.clone(), k)) } } }
        match s(&e, "$") {
            "ThreadDeleted" => gone.push(th.clone()),
            "WorkSet" => { let w = s(&e, "thread").to_string(); if !worked.contains(&w) { worked.push(w) } }
            "LockChanged" => locks_moved = true,
            // the bots, the uberbot or where the home is changed (a home move): the phones read bots.list again, and an open chat of the uberbot follows it
            "BotSet" | "BotDeleted" | "UberSet" => bots_moved = true,
            "SettingSet" if s(&e, "key").strip_prefix("sidebar.fold.").is_some_and(crate::bots::own::owned) || s(&e, "key").starts_with("bot.mode.") => bots_moved = true,
            "SettingSet" if matches!(s(&e, "key"), "home.moving" | "home.at" | crate::present::sections::SIDE_TABS | crate::present::sections::PANE_SHUT | crate::present::sections::PANE_SIZE) => bots_moved = true,
            // Usage polls have no thread id. Refresh only open composers, including an idle
            // thread whose provider just reported a new window after the previous one expired.
            "SettingSet" if s(&e, "key") == "accounts.inventory" => {
                allowances.extend(["claude".to_string(), "codex".to_string()]);
            }
            "SettingSet" if s(&e, "key").starts_with("allowance.") => {
                let provider = &s(&e, "key")["allowance.".len()..];
                if !provider.contains('.') { allowances.insert(provider.to_string()); }
            }
            "SettingSet" if s(&e, "key").starts_with("plan.once.") || s(&e, "key").starts_with("plan.executing.") => {
                let t = s(&e, "key").rsplit_once('.').map(|x| x.1).unwrap_or("");
                if !t.is_empty() && !upsert.contains(&t.to_string()) { upsert.push(t.to_string()) }
            }
            // the next prompt its agent predicted goes to that thread's row; the switch in Settings to every open thread's
            "SettingSet" if s(&e, "key").starts_with("suggest.") => {
                let t = &s(&e, "key")["suggest.".len()..];
                if !t.is_empty() && !upsert.iter().any(|x| x == t) { upsert.push(t.to_string()) }
            }
            "SettingSet" if s(&e, "key") == crate::present::suggest::ON => {
                for (_, t) in &subs.subs { if let Topic::Thread(x) = t { if !upsert.contains(x) { upsert.push(x.clone()) } } }
            }
            "SettingSet" if s(&e, "key").starts_with("autosettle.read.") => {
                let t = s(&e, "key").strip_prefix("autosettle.read.").unwrap_or("");
                if !t.is_empty() && !upsert.contains(&t.to_string()) { upsert.push(t.to_string()) }
            }
            "SettingSet" if s(&e, "key") == crate::settings::models::FAVORITES_KEY => {
                let favs = crate::settings::models::parse_favorite_keys(s(&e, "value"));
                for &sub in &lists { out.push(d(sub, "favorites", json!({"favorites": favs}))); }
            }
            "SettingSet" if matches!(s(&e, "key"), crate::push::SOUND | crate::push::SOUND_VOLUME) => {
                let on = crate::push::sound_on(hub.setting(crate::push::SOUND).await.as_deref());
                let vol = crate::push::sound_volume(hub.setting(crate::push::SOUND_VOLUME).await.as_deref());
                for &sub in &lists { out.push(d(sub, "notifySound", json!({"notifySound": on, "notifySoundVolume": vol}))); }
            }
            "ProjectCreated" | "ProjectRenamed" => projects.push((s(&e, "id").to_string(), true)),
            "ProjectRemoved" => projects.push((s(&e, "id").to_string(), false)),
            // Assistant blocks enter the timeline only when posted, including blocks before a tool.
            "MessagePosted" if subs.watches(&th) => {
                let (id, role) = (s(&e, "msg"), s(&e, "role"));
                // as a page has it: a quote's Buy now link ready to open, and the hub's note to the agent marked so no phone shows it
                let (said, voice) = crate::voice::mark::split(s(&e, "text"));
                let incoming = crate::present::thread::incoming_info(id, role, &said);
                let kind = if incoming.is_some() { "note" } else { match role { "user" => "user", "assistant" => "assistant", _ => "note" } };
                let at = ms(e["at"].as_u64().unwrap_or(0));
                let mut en = if let Some(inc) = incoming {
                    let mut en = json!({"id":id,"kind":"note","label":inc.mobile_label(),"tone":inc.tone,"text":crate::settings::order::pay_shown(&inc.body),"at":at});
                    if inc.category == "review" { en["card"] = json!("review") }
                    en
                } else if kind == "user" { user_entry(id, &said, at) }
                else { json!({"id":id,"kind":kind,"text":crate::settings::order::pay_shown(&said),"at":at}) };
                if let Some(v) = voice { en["voice"] = v.json() }
                if kind == "user" { with_attached(&mut en, &said) }
                let bot = bot_chat(&th);
                let backend = bot && {
                    use std::collections::hash_map::Entry;
                    let (text, kind) = (s(&e, "text"), match e["personTurn"].as_bool() { Some(true) => "turn:person", Some(false) => "turn:backend", None => "" });
                    let backend = match last_in.entry(th.clone()) {
                        Entry::Occupied(t) => t.into_mut().step(id, true, role, kind, text),
                        Entry::Vacant(t) => {
                            let history = bot_turn_before(hub, &th, start);
                            let turn = crate::present::thread::Turnk::first_step(id, role, kind, text, history).await;
                            t.insert(turn).backend
                        }
                    };
                    backend && role == "assistant" && !crate::present::thread::told_row(id)
                };
                if crate::present::thread::hidden(bot, id, role, s(&e, "text")) || backend { en["agentOnly"] = json!(true) }
                if let Some(a) = e.get("attachments") { en["attachments"] = a.clone() }
                else if kind == "user" {
                    if let Some(a) = desktop_images(&hub.cfg.home, &th, &said) { en["attachments"] = a }
                }
                if kind == "assistant" {
                    with_images(&mut en, s(&e, "text"), &th); with_files(&mut en, s(&e, "text"), &th); with_copy(&mut en);
                    let push_raw = e.get("push").filter(|v| v.is_object()).map(|v| format!("push{v}")).unwrap_or_default();
                    if let Some(p) = crate::present::mailpush::card(id, &push_raw, s(&e, "text"), e["at"].as_u64().unwrap_or(0)) { en["push"] = p }
                    enrich_replies(hub, &th, std::slice::from_mut(&mut en)).await;
                }
                if kind == "user" { with_refs(&mut en); with_skill_refs(&mut en, &th); if let Some(x) = recalled(hub, &th, id) { if let Some(c) = x.get("clientId") { en["clientId"] = c.clone() } } }
                crate::present::reflabel::with_links(&mut en, &th, &mut Default::default());
                if kind != "assistant" || !s(&e, "text").trim().is_empty() { entry = Some(en) }
            }
            "MessageAttached" if subs.watches(&th) => {
                // This replaces the whole bubble. The post normally travels in this batch, even
                // for a subscriber that sees it before the send result is cached.
                let id = s(&e, "msg"); let at = ms(e["at"].as_u64().unwrap_or(0));
                let posted = out.iter().rev().find(|f| f["k"] == "entry" && f["thread"] == th && f["entry"]["kind"] == "user" && f["entry"]["id"] == id);
                entry = posted.map(|f| f["entry"].clone()).or_else(|| recalled(hub, &th, id));
                if entry.is_none() { entry = post_before(hub, &th, id, start).await }
                // Without a whole entry, an image-only replacement would erase the caption.
                if let Some(en) = &mut entry { en["at"] = json!(at); en["attachments"] = e["attachments"].clone() }
            }
            "ActivityLogged" if subs.watches(&th) => entry = {
                let (tone, kind, sum) = (s(&e, "tone"), s(&e, "kind"), s(&e, "summary"));
                if crate::present::thread::snap_line(sum).is_some() { restore_push(hub, &th, s(&e, "act")).await } // the turn's snapshot: no row; its message gains Restore to before this
                else if tone == "warn" && !noise_shows(hub, &th, s(&e, "act")).await { None } // the same warning again
                else { act_entry(&th, s(&e, "act"), tone, kind, if bot_chat(&th) { crate::present::thread::steer_said(tone, kind, sum) } else { sum }, ms(e["at"].as_u64().unwrap_or(0))) }
            },
            "AskOpened" if subs.watches(&th) => entry = Some(ask_entry_for(hub, &e, None).await),
            // the only alert a phone hears on its socket: what the uberbot's gate let through (push), and its clear
            "PushSent" => { for &sub in &lists { out.push(d(sub, "notify", ext::notify_of(&e))) } }
            "PushCleared" => { for &sub in &lists { out.push(d(sub, "clear", ext::clear_of(&e))) } }
            // the whole ask again, answered (an AskClosed names only the ask: its thread and question come from its AskOpened)
            "AskClosed" if subs.watches(&th) => { let id = s(&e, "id"); entry = Some(match &opened { Some(o) => ask_entry(o, Some(s(&e, "answer"))), None => json!({"id":format!("ask:{id}"),"kind":"ask","text":"","at":ms(e["at"].as_u64().unwrap_or(0)),"ask":{"id":id,"state":"answered","question":"","options":[],"answered":s(&e,"answer")}}) }); }
            // an agent asked for a secret, or the ask ended: the phone reads the list again (`secret.asks`). Only a name and a thread: no value ever passes here
            "SettingSet" if s(&e, "key").starts_with("secret.ask.") => {
                let t: Value = serde_json::from_str(s(&e, "value")).unwrap_or(Value::Null); let at = s(&t, "thread").to_string();
                let open: Vec<(u64, String)> = subs.subs.iter().filter_map(|(i, t)| match t { Topic::Thread(x) if at.is_empty() || *x == at => Some((*i, x.clone())), _ => None }).collect(); // (an ended ask names no thread: each open thread looks again)
                for (sub, x) in open { out.push(d(sub, "secret", json!({"thread":x}))) }
            }
            "SettingSet" if s(&e, "key").starts_with(crate::present::launched::PREFIX) => {
                if let Some((lth, lmsg)) = crate::present::launched::parse_key(s(&e, "key")) {
                    if subs.watches(lth) {
                        if let Some(mut en) = entry_again(hub, lth, lmsg, s(&e, "value")).await {
                            push_projects(hub, std::slice::from_mut(&mut en));
                            for sub in subs.threads(lth) {
                                out.push(d(sub, "entry", json!({"thread": lth, "entry": en})));
                            }
                        }
                    }
                }
            }
            // a bot's message turned out to answer one of the person's (bots/mail/loops.rs): the entry again, with its reference. None yet: it is logged next, and has it then
            "SettingSet" if s(&e, "key").starts_with(crate::present::replyref::PREFIX) => {
                if let Some((lth, lmsg)) = crate::present::replyref::parse_key(s(&e, "key")).filter(|(t, _)| subs.watches(t)) {
                    let launched = hub.setting(&crate::present::launched::key(lth, lmsg)).await.unwrap_or_default();
                    if let Some(mut en) = entry_again(hub, lth, lmsg, &launched).await {
                        push_projects(hub, std::slice::from_mut(&mut en));
                        for sub in subs.threads(lth) { out.push(d(sub, "entry", json!({"thread": lth, "entry": en}))) }
                    }
                }
            }
            // a message or a room's post was deleted (session/msgdel.rs): an open thread drops the entry; every list hears of the room's (a room has no subscription of its own)
            "MessageDeleted" => { for sub in subs.threads(&th) { out.push(d(sub, "entry.removed", json!({"thread":th,"id":s(&e, "msg")}))) } }
            "RoomPostDeleted" => { for &sub in &lists { out.push(d(sub, "room.post.removed", json!({"room":s(&e, "room"),"id":s(&e, "id")}))) } }
            "TurnChanged" => { for sub in subs.threads(&th) { out.push(d(sub, "turn", json!({"thread":th,"state":turn_word(s(&e, "state"))}))) }
                if let Some(r) = swarm_of(&th) { if !swarms.contains(&r) { swarms.push(r) } } },
            "TurnQueued" | "QueueEdited" | "QueueRemoved" | "QueueMoved" | "QueueTaken" | "QueueTakenOne" => {
                for sub in subs.threads(&th) { out.push(d(sub, "queue", json!({"thread":th}))) }
            }
            // a swarm's board or members moved (docs/SWARM.md): the phone reads `swarm.get {since}` again
            // a plain room made, changed or deleted: the lists read bots.list again (its row is under its project or in the Crew list)
            "RoomDeleted" => bots_moved = true,
            "RoomSet" if !is_swarm(s(&e, "id")) => bots_moved = true,
            "RoomSet" | "RoomPosted" => { let r = if s(&e, "$") == "RoomSet" { s(&e, "id") } else { s(&e, "room") }.to_string(); if is_swarm(&r) && !swarms.contains(&r) { swarms.push(r) } },
            _ => {}
        }
        if !th.is_empty() && !matches!(s(&e, "$"), "ThreadDeleted") && !th.starts_with("remind") { if !upsert.contains(&th) { upsert.push(th.clone()) } }
        if let Some(mut en) = entry {
            push_projects(hub, std::slice::from_mut(&mut en));
            let reply = s(&e, "$") == "MessagePosted" && s(&e, "role") == "assistant";
            for sub in subs.threads(&th) {
                let mut body = json!({"thread":th,"entry":en});
                if let Some(ids) = if reply { subs.live.beside(hub, sub, seq) } else { None } { body["paras"] = ids }
                out.push(d(sub, "entry", body))
            }
        }
    }
    // a lock moving changes the rows of every thread with a place on it, so each open thread is sent its own again
    if locks_moved { for (_, t) in &subs.subs { if let Topic::Thread(th) = t { if !worked.contains(th) { worked.push(th.clone()) } } } }
    for (sub, th, k) in &viewed { let v = hub.sub_view_for(th, k).await;
        match subs.sub_held.get_mut(sub) { Some(held) => { let body = open::sub_parts(th, k, &v, held); if !is_empty_parts(&body) { out.push(d(*sub, "sub.d", body)) } }
            None => out.push(d(*sub, "sub", json!({"thread":th,"key":k,"view":v}))) } }
    for th in &worked {
        let targets = subs.threads(th);
        if targets.is_empty() { continue }
        let subs_now = ext::work_now(hub, th).await;
        for sub in targets { out.push(d(sub, "work", json!({"thread":th,"subs":subs_now}))) }
    }
    // a bot's own thread began, moved on, asked or left: the bot's row lists it (present/botwork.rs)
    if !bots_moved && !lists.is_empty() && !rowed.is_empty() { let g = hub.model().await; bots_moved = rowed.iter().any(|t| g.threads.get(t).is_some_and(|x| crate::bots::own::owned(&x.project))) }
    if bots_moved { for &sub in &lists { out.push(d(sub, "bots", json!({}))) } }
    if locks_moved && !lists.is_empty() { let l = ext::locks_now(hub).await; for &sub in &lists { out.push(d(sub, "locks", json!({"locks":l}))) } }
    for r in &swarms { for &sub in &lists { out.push(d(sub, "swarm", json!({"room":r}))) } }
    // Only list subscriptions consume project counts. A thread-only connection
    // can skip the full project snapshot, and unrelated changes need no model read.
    if lists.is_empty() {
        upsert.retain(|th| subs.watches(th));
        gone.retain(|th| subs.watches(th));
        projects.clear();
    }
    if upsert.is_empty() && gone.is_empty() && projects.is_empty() && allowances.is_empty() { return out }
    let (snaps, moved, projs) = {
        let g = hub.model().await;
        let mut moved: Vec<String> = vec![];
        if !lists.is_empty() {
            for th in &upsert {
                if let Some(t) = g.threads.get(th) {
                    if !projects.iter().any(|(i, _)| *i == t.project) && !moved.contains(&t.project) {
                        moved.push(t.project.clone());
                    }
                }
            }
        }
        if !allowances.is_empty() {
            for (_, topic) in &subs.subs {
                let Topic::Thread(th) = topic else { continue };
                if !upsert.contains(th) && g.threads.get(th).is_some_and(|t| !t.deleted && allowances.contains(&t.provider)) {
                    upsert.push(th.clone());
                }
            }
        }
        let snaps = ThreadSnap::capture_many(hub.store.path(), &g, upsert.iter().map(String::as_str));
        let projs = if !moved.is_empty() || projects.iter().any(|(_, alive)| *alive) {
            capture_projects(&g)
        } else {
            HashMap::new()
        };
        (snaps, moved, projs)
    };
    let batch = ThreadRowBatch::build(hub, &upsert);
    let moved: Vec<String> = moved.into_iter().filter(|pid| upsert.iter().any(|th| !batch.is_run_hidden(th) && snaps.get(th).is_some_and(|s| s.meta.project == *pid))).collect();
    let asks = open_ask_counts(hub);
    for th in &upsert { if let Some(s) = snaps.get(th) {
        let targets: Vec<u64> = if batch.is_run_hidden(th) { subs.threads(th) } else { lists.iter().copied().chain(subs.threads(th)).collect() };
        if targets.is_empty() { continue }
        let t = thread_json_batched_from_snap(hub, th, s, &asks, &batch);
        for sub in targets { out.push(d(sub, "thread", json!({"thread":t}))) }
    } }
    // pushed only when a count moved (a message in a thread leaves them as they were)
    for pid in &moved { if let Some(pj) = merged_row(hub, &projs, &asks, pid) { let key = (pj["threadCount"].as_u64().unwrap_or(0), pj["settledCount"].as_u64().unwrap_or(0));
        if subs.counts.insert(pid.clone(), key) != Some(key) { for &sub in &lists { out.push(d(sub, "project", json!({"project":pj}))) } } } }
    for th in &gone { for sub in lists.iter().copied().chain(subs.threads(th)) { out.push(d(sub, "thread.removed", json!({"id":th}))) } }
    for (id, alive) in &projects { for &sub in &lists { match alive.then(|| merged_row(hub, &projs, &asks, id)).flatten() { Some(p) => out.push(d(sub, "project", json!({"project":p}))), None => out.push(d(sub, "project.removed", json!({"id":id}))) } } }
    out
}
/// Zero-allocation 128-bit structural fingerprint of `far_pushes`'s thread fields over `machines::thread_json`,
/// computed directly from mirror `State`/`Thread` without `f.page()` disk reads or heap allocations.
pub(super) fn far_thread_digest(t: &crate::state::Thread, asking: bool, project: &str, away: &Value, suggest: Option<&str>) -> u128 {
    use std::hash::{Hash, Hasher};
    let state: u8 = if asking {
        3
    } else {
        match t.turn {
            crate::state::Turn::Running => 1,
            crate::state::Turn::Failed => 2,
            _ => 0,
        }
    };
    let (pinned, settled, _) = shelf_flags(t);
    let updated = ms(t.activity.max(t.created));
    fn feed_fields(
        h: &mut impl Hasher,
        updated: u64,
        state: u8,
        title: &str,
        settled: bool,
        archived: bool,
        pinned: bool,
        project: &str,
        away: &Value,
        suggest: Option<&str>,
    ) {
        updated.hash(h);
        state.hash(h);
        title.len().hash(h);
        title.hash(h);
        settled.hash(h);
        archived.hash(h);
        pinned.hash(h);
        project.len().hash(h);
        project.hash(h);
        hash_value(away, h);
        match suggest {
            Some(p) => { 1u8.hash(h); p.len().hash(h); p.hash(h); }
            None => 0u8.hash(h),
        }
    }
    let mut h1 = std::collections::hash_map::DefaultHasher::new();
    let mut h2 = Fnv64::new();
    feed_fields(&mut h1, updated, state, &t.title, settled, t.archived, pinned, project, away, suggest);
    feed_fields(&mut h2, updated, state, &t.title, settled, t.archived, pinned, project, away, suggest);
    ((h1.finish() as u128) << 64) | (h2.finish() as u128)
}

/// The pushes for the linked machines' threads, which no log line of this hub announces: their mirrors are read again every few seconds, and what moved is pushed
/// (`thread` rows to a lists subscription, `thread.removed`, and for an open far thread its new `entry` rows and its `turn`). Nothing is pushed when nothing moved.
async fn far_pushes(hub: &Hub, subs: &mut Subs) -> Vec<Value> {
    prof!("data.far_pushes");
    let mut out = vec![];
    let lists = subs.lists();
    if !lists.is_empty() {
        let threads_fp = FarThreadsFp::of(hub);
        let proj_fp = MergedProjFp::of(hub, threads_fp.clone());
        let suggest_on_now = crate::present::suggest::on(&setting_of(crate::present::suggest::ON));
        let need_far_threads = subs.far_threads_fp.as_ref() != Some(&threads_fp) || subs.far_suggest_on != Some(suggest_on_now);
        let mut need_projs = subs.proj_fp.as_ref() != Some(&proj_fp);
        let mut new_local_sig: Option<u64> = None;
        if need_projs {
            let far_unchanged = subs.proj_fp.as_ref().is_some_and(|prev| prev.far == proj_fp.far);
            new_local_sig = local_projects_signature(hub);
            if far_unchanged && new_local_sig.is_some() && new_local_sig == subs.local_proj_sig {
                subs.proj_fp = Some(proj_fp.clone());
                need_projs = false;
            }
        }
        if need_far_threads || need_projs {
            let local_rows = if need_projs {
                Some(local_project_rows_cached(hub, new_local_sig).await)
            } else {
                None
            };
            let first = subs.far_seen.is_none();
            let prev_seen = subs.far_seen.as_ref();
            let suggest_on = need_far_threads && suggest_on_now;
            let env_unchanged = !first
                && subs.far_suggest_on == Some(suggest_on_now)
                && subs.far_threads_fp.as_ref().is_some_and(|prev| {
                    prev.mirrors_gen == threads_fp.mirrors_gen
                        && prev.mirrors_names == threads_fp.mirrors_names
                        && prev.registry_fp == threads_fp.registry_fp
                        && prev.roots_gen == threads_fp.roots_gen
                        && prev.join_rev == threads_fp.join_rev
                });
            let (updated_machines, changed_ids, removed_ids, join, rows): (
                Vec<(String, FarMachineRev, HashMap<String, u128>)>,
                Vec<String>,
                Vec<String>,
                HashMap<String, String>,
                HashMap<String, Value>,
            ) = with_far(hub, "", |far, un, pick| {
                let mut updated_machines = Vec::new();
                let mut changed_ids = Vec::new();
                let mut removed_ids = Vec::new();
                if need_far_threads {
                    let mut all_now_ids: HashSet<String> = if !env_unchanged && !first {
                        HashSet::with_capacity(prev_seen.map_or(0, |m| m.values().map(|(_, t)| t.len()).sum()))
                    } else {
                        HashSet::new()
                    };
                    for (mname, st) in machines::shown_far(far, pick) {
                        let rev = far_machine_threads_rev(st, suggest_on);
                        let prev_m = prev_seen.and_then(|s| s.get(mname.as_str()));
                        if env_unchanged && prev_m.is_some_and(|(r, _)| *r == rev) {
                            continue;
                        }
                        let fallback_mark;
                        let mark = match un.marks.get(mname) {
                            Some(m) => m,
                            None => {
                                fallback_mark = crate::mirror::mark_of(mname, false);
                                &fallback_mark
                            }
                        };
                        let away = &mark["away"];
                        let open_asks: HashSet<&str> = if st.asks.is_empty() {
                            HashSet::new()
                        } else {
                            st.asks.values().filter(|(_, open)| *open).map(|(th, _)| th.as_str()).collect()
                        };
                        let mut m_map: HashMap<String, u128> = HashMap::with_capacity(prev_m.map_or(st.threads.len().min(256), |(_, m)| m.len()));
                        for (id, t) in &st.threads {
                            if t.deleted || st.run_hidden(id) || t.project == crate::sidebar::SCRATCH || crate::sidebar::is_chats(&t.project) {
                                continue;
                            }
                            if m_map.contains_key(id) { continue }
                            let shown_proj = machines::project_shown(&t.project, un.far);
                            let asking = !open_asks.is_empty() && open_asks.contains(id.as_str());
                            let suggest = suggest_on.then(|| crate::present::suggest::shown(st, id)).flatten();
                            let digest = far_thread_digest(t, asking, &shown_proj, away, suggest.as_deref());
                            if !first {
                                let prev_d = if env_unchanged {
                                    prev_m.and_then(|(_, m)| m.get(id))
                                } else {
                                    prev_seen.and_then(|s| s.values().find_map(|(_, m)| m.get(id)))
                                };
                                if prev_d != Some(&digest) {
                                    changed_ids.push(id.clone());
                                }
                                if !env_unchanged {
                                    all_now_ids.insert(id.clone());
                                }
                            }
                            m_map.insert(id.clone(), digest);
                        }
                        if env_unchanged {
                            if let Some((_, old_m)) = prev_m {
                                for id in old_m.keys() {
                                    if !m_map.contains_key(id) {
                                        removed_ids.push(id.clone());
                                    }
                                }
                            }
                        }
                        updated_machines.push((mname.clone(), rev, m_map));
                    }
                    if !env_unchanged && !first {
                        if let Some(prev) = prev_seen {
                            for (_, old_m) in prev.values() {
                                for id in old_m.keys() {
                                    if !all_now_ids.contains(id) {
                                        removed_ids.push(id.clone());
                                    }
                                }
                            }
                        }
                    }
                }
                let join = if !changed_ids.is_empty() {
                    un.far.clone()
                } else {
                    HashMap::new()
                };
                let rows: HashMap<String, Value> = if let Some(local_rows) = local_rows.as_deref() {
                    merged_rows_from_local(local_rows, far, un).into_iter().map(|x| (x.1, x.2)).collect()
                } else {
                    HashMap::new()
                };
                (updated_machines, changed_ids, removed_ids, join, rows)
            });
            if need_far_threads {
                if !changed_ids.is_empty() {
                    let empty_snaps = HashMap::new();
                    let empty_asks = HashMap::new();
                    let mut built = thread_rows_batch_from_snaps(hub, &empty_snaps, &changed_ids, &empty_asks, &join);
                    for id in &changed_ids {
                        if let Some(t) = built.remove(id) {
                            for &sub in &lists { out.push(d(sub, "thread", json!({"thread":t}))) }
                        }
                    }
                }
                if !first {
                    for id in &removed_ids {
                        for &sub in &lists { out.push(d(sub, "thread.removed", json!({"id":id}))) }
                    }
                }
                if env_unchanged {
                    let seen = subs.far_seen.get_or_insert_with(HashMap::new);
                    for (mname, rev, m_map) in updated_machines {
                        seen.insert(mname, (rev, m_map));
                    }
                } else {
                    let mut seen = HashMap::with_capacity(updated_machines.len());
                    for (mname, rev, m_map) in updated_machines {
                        seen.insert(mname, (rev, m_map));
                    }
                    subs.far_seen = Some(seen);
                }
                subs.far_suggest_on = Some(suggest_on_now);
                subs.far_threads_fp = Some(threads_fp);
            }
            if need_projs {
                // the merged project rows move with no log line here (a linked machine's origins learned, it away or back, its rows from the registry): each
                // row that changed is pushed, one that went is removed
                let firstp = subs.proj_seen.is_none(); let before = subs.proj_seen.take().unwrap_or_default(); let mut now: HashMap<String, u64> = HashMap::with_capacity(rows.len());
                for (id, r) in &rows { let digest = value_hash_u64(r); if !firstp && before.get(id) != Some(&digest) { for &sub in &lists { out.push(d(sub, "project", json!({"project":r}))) } } now.insert(id.clone(), digest); }
                if !firstp { for id in before.keys().filter(|i| !now.contains_key(*i)) { for &sub in &lists { out.push(d(sub, "project.removed", json!({"id":id}))) } } }
                subs.proj_seen = Some(now);
                subs.proj_fp = Some(proj_fp);
                subs.local_proj_sig = new_local_sig;
            }
        }
    }
    let open: Vec<String> = subs.subs.iter().filter_map(|(_, t)| match t { Topic::Thread(x) if machines::is_far(x) => Some(x.clone()), _ => None }).collect();
    if let Some(f) = hub.far() { for th in open {
        let Some(page) = f.page(&th, 0, 32) else { continue };
        let mut rows: Vec<&crate::model::Row> = page.rows.iter().filter(|r| r.thread == th).collect(); rows.sort_by_key(|r| r.ord);
        let turn = hub.mirrors().shown(|far| machines::holder(far, &th).map_or(String::new(), |(_, st)| st.threads.get(&th).map_or(String::new(), |t| turn_word(t.turn.word()).to_string())));
        let targets = subs.threads(&th); let bot = far_bot(hub, &th);
        let known = subs.far_rows.entry(th.clone()).or_insert_with(|| (rows.iter().map(|r| r.id.clone()).collect(), turn.clone()));
        // Only new visible rows need bot history. Share it across this page's entries.
        let backend = std::cell::OnceCell::new();
        let mut noise = crate::present::thread::Noise::default();
        for r in rows {
            let shows = noise.shown(r.kind == "msg", &r.role, &r.akind, &r.text);
            if !known.0.insert(r.id.clone()) || !shows { continue }
            let hidden = backend.get_or_init(|| {
                if !bot { return HashSet::new() }
                backend_of(&th, &page.rows, far_older(&f, &th, &page.rows))
            });
            if let Some(mut en) = row_entry_hid(r, bot, hidden) {
                enrich_replies_far(hub, &th, std::slice::from_mut(&mut en));
                enrich_launched_far(hub, &th, std::slice::from_mut(&mut en));
                push_projects(hub, std::slice::from_mut(&mut en));
                for sub in &targets { out.push(d(*sub, "entry", json!({"thread":th,"entry":en}))) }
            }
        }
        if known.1 != turn && !turn.is_empty() { known.1 = turn.clone(); for sub in &targets { out.push(d(*sub, "turn", json!({"thread":th,"state":turn}))) } }
        // the next prompt its agent predicted came or went: its row again
        let guess = far_guess(hub, &th);
        if subs.far_suggest.get(&th).map_or("", String::as_str) != guess {
            let join = with_far(hub, "", |_, un, _| un.far.clone());
            if let Some(t) = thread_row_from_snap(hub, None, &th, &HashMap::new(), &join) { for sub in &targets { out.push(d(*sub, "thread", json!({"thread":t}))) } }
            subs.far_suggest.insert(th.clone(), guess);
        }
    } }
    out
}
fn far_guess(hub: &Hub, th: &str) -> String {
    if !crate::present::suggest::on(&setting_of(crate::present::suggest::ON)) { return String::new() }
    hub.mirrors().shown(|far| machines::holder(far, th).and_then(|(_, st)| crate::present::suggest::shown(st, th)).unwrap_or("").to_string())
}
/// What an open far thread already shows when it is subscribed to: what the mirror adds after this is pushed (`far_pushes`).
fn far_seed(hub: &Hub, subs: &mut Subs, th: &str) {
    if !machines::is_far(th) || subs.far_rows.contains_key(th) { return }
    let Some(page) = hub.far().and_then(|f| f.page(th, 0, 32)) else { return };
    let turn = hub.mirrors().shown(|far| machines::holder(far, th).map_or(String::new(), |(_, st)| st.threads.get(th).map_or(String::new(), |t| turn_word(t.turn.word()).to_string())));
    subs.far_rows.insert(th.to_string(), (page.rows.iter().filter(|r| r.thread == th).map(|r| r.id.clone()).collect(), turn));
}
/// A thread's row again for the lists and the thread's own subscriptions, when its memory progress moved (no log line says so).
async fn memory_pushes(hub: &Hub, th: &str, subs: &Subs) -> Vec<Value> {
    let targets: Vec<u64> = subs.lists().into_iter().chain(subs.threads(th)).collect();
    if targets.is_empty() || th.is_empty() { return vec![] }
    let Some(snap) = ({ let g = hub.model().await; ThreadSnap::capture(hub.store.path(), &g, th) }) else { return vec![] };
    let asks = open_ask_counts(hub);
    let t = thread_json_from_snap(hub, th, &snap, &asks);
    targets.into_iter().map(|sub| d(sub, "thread", json!({"thread":t}))).collect()
}
/// Bot chats have no project, so even a full shell.sync cannot repair a cached
/// row after a turn ends offline. Clients fetch bots.list on reconnect.
/// Refresh just those rows on the existing list subscription, without opening
/// the conversations or advancing the subscription's event cursor.
async fn crew_rows(hub: &Arc<Hub>, ids: &[String]) -> (Vec<Value>, Vec<String>) {
    let cached_previews = ThreadSnap::snapshot_previews(hub.store.path(), ids.iter().map(String::as_str));
    let (mut snaps, mut deleted) = {
        let g = hub.model().await;
        let snaps = ThreadSnap::capture_many_with_previews(&g, ids.iter().map(String::as_str), &cached_previews);
        let deleted: Vec<String> = ids.iter()
            .filter(|id| g.threads.get(id.as_str()).is_some_and(|t| t.deleted))
            .cloned()
            .collect();
        (snaps, deleted)
    };
    previews::fill(hub, &mut snaps).await;
    let has_far = ids.iter().any(|id| machines::is_far(id));
    let join = if has_far {
        with_far(hub, "", |_, un, _| un.far.clone())
    } else { HashMap::new() };
    if has_far {
        hub.mirrors().shown(|fars| {
            for id in ids {
                if machines::is_far(id)
                    && fars.iter().any(|(_, st)| st.threads.get(id).is_some_and(|t| t.deleted))
                {
                    deleted.push(id.clone());
                }
            }
        });
    }
    let mut rows = thread_rows_batch_from_snaps(hub, &snaps, ids, &open_ask_counts(hub), &join);
    let live = ids.iter().filter_map(|id| rows.remove(id)).collect();
    (live, deleted)
}
async fn crew_pushes(hub: &Arc<Hub>, subs: &mut Subs, ids: &[String]) -> Vec<Value> {
    let lists = subs.lists();
    if lists.is_empty() || ids.is_empty() { return vec![] }
    let mut out = if subs.far_seen.is_none() && ids.iter().any(|id| machines::is_far(id)) {
        // Seed the mirror diff baseline before emitting far crew rows so a turn
        // finishing before the first far_beat is pushed instead of silently baselined.
        far_pushes(hub, subs).await
    } else { vec![] };
    let (rows, deleted) = crew_rows(hub, ids).await;
    for row in rows {
        for &sub in &lists {
            out.push(d(sub, "thread", json!({"thread": row})));
        }
    }
    for id in deleted {
        for &sub in &lists {
            out.push(d(sub, "thread.removed", json!({"id": id})));
        }
    }
    out
}
/// Out-of-band UI updates. Raw agent deltas belong to the log protocol only.
fn viewer_activity(f: &Value, viewer: &str, subscribed: bool) -> Option<Value> {
    let thread = s(f, "thread");
    if thread.is_empty() || !(subscribed || viewer == thread) { return None }
    Some(json!({"t":"d","k":"viewer.agent_activity","thread":thread,"activity":f["activity"]}))
}

fn live_pushes(f: &Value, subs: &Subs) -> Vec<Value> {
    let th = s(f, "thread"); let mut out = vec![];
    match s(f, "t") {
        // what a thread's queue strip shows changed with no line in the log (a message on its way to another machine: net/farsend.rs): ask thread.queue again
        "queue" => for sub in subs.threads(th) { out.push(d(sub, "queue", json!({"thread":th}))) },
        // a clone's progress (commands/clone): every app, each client follows the jobs it started; the repository list or GitHub's sign-in moved
        "clone" => out.push(json!({"t":"d","k":"clone","clone":f["job"]})),
        "clone.repos" => out.push(json!({"t":"d","k":"clone.repos"})),
        "clone.signin" => out.push(json!({"t":"d","k":"clone.signin","signin":f["signin"]})),
        // the hub the person's home moved to (net/homemove.rs): the phone adds it by itself
        "info" => out.extend(phone_info_frame(f)),
        _ => {}
    }
    out
}

/// The hub info a phone gets as `{"t":"info"}` frames: the hub offer, the management panels' state and data (`mgmt.*`, docs/MANAGEMENT.md)
/// and the design checks (`kicad.checks.*`).
/// An info frame as a phone gets it: only its keys `phone_info` keeps; None when none is left.
pub fn phone_info_frame(v: &Value) -> Option<Value> {
    let keep: serde_json::Map<String, Value> = v["info"].as_object()?.iter().filter(|(k, _)| phone_info(k)).map(|(k, v)| (k.clone(), v.clone())).collect();
    (!keep.is_empty()).then(|| json!({"t":"info","info":keep}))
}
pub fn phone_info(key: &str) -> bool { key == "keybinds.changed" || key == "hub.offer" || key == "hub.back" || key == "hub.notice" || key == crate::settings::provider_notice::INFO_KEY || key == crate::enterprise::policy::INFO_KEY || key == "enterprise.status" || key.starts_with("mgmt.") || key.starts_with("kicad.checks.") || key.starts_with("review.") }


async fn handle_for(hub: &Arc<Hub>, c: &mut Conn, subs: &mut Subs, v: &Value, is_browser: bool) -> Value {
    let (id, m, p) = (v["id"].clone(), s(v, "m"), v.get("p").cloned().unwrap_or(Value::Null));
    let res = match m {
        "subscribe" => match (s(&p, "topic"), s(&p, "thread")) {
            ("lists", _) => { subs.next += 1; subs.subs.push((subs.next, Topic::Lists)); Ok(json!({"sub":subs.next})) }
            ("thread", th) if hub.model().await.threads.get(th).map_or(false, |t| !t.deleted) || hub.far().map_or(false, |f| f.has(th)) => { subs.next += 1; subs.subs.push((subs.next, Topic::Thread(th.into()))); far_seed(hub, subs, th);
                let mut r = json!({"sub":subs.next}); if live::asked(&p) { live::caught_up(hub, subs.live.seen).await; r["paras"] = live::begin(hub, &mut subs.live, subs.next, th).await } Ok(r) }
            ("browser", th) if ext::known_any(hub, &*hub.model().await, th) => {
                subs.next += 1;
                // Native phones use this owner for shot notifications and the JPEG path.
                let owner = if is_browser { th.to_owned() } else { crate::term::driver::browser_owner(hub, th) };
                let th = owner.as_str();
                subs.subs.push((subs.next, Topic::Browser(owner.clone())));
                let info = hub.info_arc();
                Ok(json!({"sub":subs.next,
                    "owner":owner, "tabs":s(&info, &format!("browser.tabs.{th}")),
                    "drive":s(&info, &format!("drive.{th}"))}))
            }
            ("browser" | "thread", _) => Err(err("unknown thread")),
            // feature "subview": one subagent's view, pushed whole (`k:"sub"` {thread, key, view}) when its log, its row or its turn moves
            ("sub", th) if !s(&p, "key").is_empty() && hub.model().await.threads.get(th).map_or(false, |t| !t.deleted) => { subs.next += 1; subs.subs.push((subs.next, Topic::Sub(th.into(), s(&p, "key").into())));
                // `parts:1`: pushes `k:"sub.d"` with what moved (the first one everything), not the whole view each step
                if p["parts"] == json!(1) { subs.sub_held.insert(subs.next, HashMap::new()); }
                Ok(json!({"sub":subs.next})) }
            ("sub", _) => Err(err("unknown thread or key")),
            _ => Err(err("topic: lists, thread, browser or sub")),
        },
        "unsubscribe" => { let n = p["sub"].as_u64().unwrap_or(0); subs.subs.retain(|(i, _)| *i != n); subs.sub_held.remove(&n); subs.live.drop_sub(n); Ok(json!({})) }
        // feature "open": the thread's page and panels in one reply, by hashed parts (data/open.rs)
        "thread.open" => open::thread_open(hub, c, subs, &p, is_browser).await,
        // feature "shell": the sidebar in one reply, by hashed parts per project (data/open.rs)
        "shell.sync" => open::shell_sync(hub, c, subs, &p, is_browser).await,
        _ => match term::call(hub, c.client, &mut subs.terms, m, &p).await { Some(r) => r, None => call(hub, c, m, &p, is_browser).await },
    };
    rpc_reply(id, res)
}

fn rpc_reply(id: Value, res: Result<Value, Value>) -> Value {
    let result = match res {
        Ok(result) => result,
        Err(e) => return err_reply(id, e),
    };
    // Keep wire order and move the owned payload instead of serializing it through json!.
    let mut reply = json!({"t":"reply","id":id,"ok":true});
    reply["result"] = result;
    reply
}

/// A request that waits on another machine (its thread or project is `<link>~<id>`, or a viewer read about a drawing watched there) is run off the socket's loop,
/// so a machine that is slow or away holds up nothing else on this phone; its reply comes when it comes.
fn waits_far(v: &Value) -> bool {
    let (m, p) = (s(v, "m"), v.get("p").unwrap_or(&Value::Null));
    if matches!(m, "kicad.blood.scene" | "kicad.blood.edit" | "kicad.blood.takeover" | "kicad.blood.review_focus") || (m == "sexcrandr.pane" && matches!(s(p, "action"), "frame" | "live")) { return true }
    if matches!(m, "machine.term.new" | "machine.term.signin") || m.starts_with("term.") { return term::far_wait(m, p) }
    if matches!(m, "subscribe" | "unsubscribe" | "thread.entries" | "thread.open" | "link.resolve") { return false }
    // A command can name a remote project in the draft itself.
    if m == "composer.run" && matches!(crate::session::composer::word_of(s(p, "text")), Some(crate::session::composer::Word::Spawn)) { return true }
    if m == "clone.repos" || m == "clone.signin" { return true } // gh may take seconds: answered later, the socket keeps answering meanwhile
    machines::is_far(s(p, "thread")) || machines::is_far(s(p, "project")) || matches!(m, "viewer.info" | "viewer.probe" | "viewer.box_select" | "viewer.mech_select")
}
/// A press on Settings' Notifications or Voice page is answered when it is on the disk, and a busy disk takes seconds: it runs beside the socket's loop, so a thread
/// opened meanwhile does not wait for it. The presses of one connection run one after the other in the order they came (two quick ones on a switch: the last one
/// stands; the key's Save and its Remove too), and the queued ones run to their end when the phone leaves, as they did in the loop.
/// Mark all as read is one too, on its own or as Unread's press.
fn is_press(m: &str, p: &Value) -> bool { matches!(m, "notify.page.act" | "voice.page.act" | "voice.key" | "push.mark_all_read") || m == "sidebar.act" && s(p, "action") == crate::present::sections::MARK_ALL_READ }
/// Review's Checks page runs KiCad's checks, and the project's own, each time it is opened: seconds. It runs beside the loop as well, one after the other on a
/// connection, so another thread opens meanwhile; those still queued when the phone leaves are dropped. (Another machine's: `waits_far`.)
/// A box ticked meanwhile (`is_tick`) goes behind the checks of its thread, beside the loop too: a run that has read the checklist would show the tick gone.
fn is_checks(m: &str, p: &Value) -> bool { m == "review.page" && s(p, "page") == "checks" && !machines::is_far(s(p, "thread")) }
fn is_tick(m: &str, p: &Value) -> bool { m == "review.tick" && !machines::is_far(s(p, "thread")) }
/// A post to a room is answered when every member has been woken: seconds. It runs beside the loop, so a thread opened behind it does not wait; the posts of one
/// connection go one after the other in the order they came, and those still queued when the phone or page leaves are posted.
fn is_post(m: &str) -> bool { matches!(m, "swarm.post" | "room.post") }
/// What must not overtake a post, as for the window (wire/beside.rs `of_rooms`): a stop, a room or a post that goes, words to a bot. The loop waits for the posts first.
fn behind_posts(m: &str) -> bool { matches!(m, "swarm.act" | "swarm.create" | "room.keep" | "room.delete" | "room.post.delete" | "bot.say" | "bot.create" | "bot.delete") }
/// The Diff page and a turn's diff are git's reading of the thread's folder: a second and more in a large one. They run beside the loop, one after the other in the order
/// they came, so the message sent or thread opened behind one does not wait; those still queued when the phone or page leaves are dropped. (Another machine's: `waits_far`.)
fn is_diff(m: &str, p: &Value) -> bool { matches!(m, "viewer.diff" | "viewer.review") && !machines::is_far(s(p, "thread")) }
/// What writes the repository or what the Diff page shows: git may hold the index while it reads (a commit beside it would fail), and two threads may share one
/// folder. The loop waits for every unfinished diff first, as it did when they ran in it (wire/beside.rs `Repo` and `Write`). A new request that writes a project's
/// files belongs here. Not keys in a terminal nor a message: they never wait for git, as for the window; and not another machine's, whose files are there.
fn behind_diffs(m: &str, p: &Value) -> bool {
    use crate::session::composer::{word_of, Word};
    !machines::is_far(s(p, "thread")) && match m {
        "viewer.hunk" | "viewer.git" | "review.code" | "review.tick" | "files.act" | "thread.restore" => true,
        "viewer.optimize" | "kicad.blood.edit" | "mgmt.bom.edit" | "plan.approve" | "plan.update" | "plan.seed" | "plan.stop" => true, // the design's files and the routing plan beside the board
        "fab.profile" => !matches!(s(p, "action"), "" | "get"),
        "composer.run" => matches!(word_of(s(p, "text")), Some(Word::Intent(b)) if !b.is_empty()),
        _ => false,
    }
}
/// The unfinished posts that request `m` goes behind; words to a thread wait for the posts it hears: it reads them in the order they were sent.
async fn posts_before(hub: &Arc<Hub>, posts: &mut Reviews, m: &str, thread: &str) -> After {
    posts.0.retain(|(_, e)| e.has_changed().is_ok());
    let words = matches!(m, "message.send" | "queue.act") && !thread.is_empty();
    let mut before = vec![];
    if !posts.0.is_empty() && (words || behind_posts(m)) {
        let bots = hub.rpc_for("bots.post");
        for (room, e) in &posts.0 {
            if behind_posts(m) || match &bots { Some(b) => b.hears(room, thread).await, None => false } { before.push(e.clone()) }
        }
    }
    After { before, _end: None }
}
/// The checks and ticks (or the posts, by room, or the diffs) of a connection that are not finished, each with its thread; one ends when its `watch::Sender` is dropped, however that happens.
#[derive(Default)] struct Reviews(Vec<(String, tokio::sync::watch::Receiver<()>)>);
impl Reviews {
    /// What a request about `thread` asked now waits for, and what to drop when it has ended.
    fn next(&mut self, thread: &str) -> After {
        self.0.retain(|(_, e)| e.has_changed().is_ok());
        let before = self.0.iter().filter(|(t, _)| t == thread).map(|(_, e)| e.clone()).collect();
        let (end, e) = tokio::sync::watch::channel(()); self.0.push((thread.to_string(), e));
        After { before, _end: Some(end) }
    }
    /// Every one that is not finished.
    fn all(&self) -> After { After { before: self.0.iter().map(|(_, e)| e.clone()).collect(), _end: None } }
}
#[derive(Default)] struct After { before: Vec<tokio::sync::watch::Receiver<()>>, _end: Option<tokio::sync::watch::Sender<()>> }
impl After { async fn turn(&mut self) { for mut e in std::mem::take(&mut self.before) { while e.changed().await.is_ok() {} } } }
/// The most presses of a connection that wait; past it the loop waits for a place, as it waited for every press before. None is dropped.
const PRESSES: usize = 32;
/// (id, method, params, what it goes behind)
type Press = (Value, String, Value, After);
async fn ordered_calls(hub: Arc<Hub>, mut c: Conn, is_browser: bool, mut rx: tokio::sync::mpsc::Receiver<Press>, late: tokio::sync::mpsc::UnboundedSender<Value>) {
    while let Some((id, m, p, mut after)) = rx.recv().await {
        after.turn().await;
        if (m.starts_with("viewer.") || is_checks(&m, &p)) && late.is_closed() { break }
        // (`answered`: one that panics is answered too, and the next ones run)
        for r in wire::beside::answered(id.clone(), async { vec![rpc_reply(id, call(&hub, &mut c, &m, &p, is_browser).await)] }).await { let _ = late.send(r); }
    }
}
/// The new sizes of terminals on other machines, for each terminal one on the way at a time: an older one that came last would stand. One that is not the newest
/// any more when its turn comes is answered and not sent. A terminal is forgotten when none of its sizes waits.
#[derive(Default)] struct Sizes(HashMap<String, Arc<(std::sync::atomic::AtomicU64, tokio::sync::Mutex<()>)>>);
struct Size { of: Arc<(std::sync::atomic::AtomicU64, tokio::sync::Mutex<()>)>, no: u64, full: bool }
impl Sizes {
    fn next(&mut self, key: &str) -> Size {
        self.0.retain(|_, t| Arc::strong_count(t) > 1);
        let of = self.0.entry(key.to_string()).or_default().clone();
        // (the map holds one, this another)
        let full = Arc::strong_count(&of) - 2 >= PRESSES;
        Size { no: if full { 0 } else { of.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1 }, of, full }
    }
}
impl Size {
    async fn set(&self, send: impl std::future::Future<Output = Result<Value, Value>>) -> Result<Value, Value> {
        if self.full { return Err(json!("too many requests to that machine are waiting")) }
        let _turn = self.of.1.lock().await;
        if self.of.0.load(std::sync::atomic::Ordering::Relaxed) != self.no { return Ok(json!({})) }
        send.await
    }
}
/// Who owns a `data/1` WebSocket connection.
/// `Native`: hub token or paired phone/desktop token, verified via `hub.admit_blocking`.
/// `Browser`: already-verified browser device session from the dedicated web ingress.
pub enum Principal {
    Native(String),
    Browser { device_id: String },
}

async fn browser_alive(hub: &Arc<Hub>, reg: &Arc<crate::net::pairing::Registry>, device_id: &str, client: u64, activity: bool) -> bool {
    if hub.setting("web.enabled").await.as_deref() != Some("1") { return false }
    if !activity { return reg.browser_connection(device_id, client, false) }
    let (r, dev) = (reg.clone(), device_id.to_string());
    tokio::task::spawn_blocking(move || r.browser_connection(&dev, client, activity)).await.unwrap_or(false)
}

/// Validates a browser principal immediately before writing any outbound frame so no reply, projection delta,
/// terminal chunk, viewer plot, or delayed response escapes after revocation, disable, or expiry.
async fn send_frame<T: futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin>(
    tx: &mut T,
    hub: &Arc<Hub>,
    browser: Option<&(String, Arc<crate::net::pairing::Registry>)>,
    client: u64,
    msg: Message,
) -> Result<bool> {
    if let Some((device_id, reg)) = browser {
        if !browser_alive(hub, reg, device_id, client, false).await {
            let _ = tx.send(Message::Close(None)).await;
            return Ok(false);
        }
    }
    tx.send(msg).await?;
    Ok(true)
}

#[inline(never)]
fn handle_for_boxed<'a>(hub: &'a Arc<Hub>, c: &'a mut Conn, subs: &'a mut Subs, v: &'a Value, is_browser: bool) -> crate::api::Fut<'a, Value> {
    Box::pin(handle_for(hub, c, subs, v, is_browser))
}

/// `z`: the codec the request asked for and this hub has (`wire::z::choose`), None for frames as they are.
pub async fn socket(hub: Arc<Hub>, s: TcpStream, json_mode: bool, token: String, host: String, z: Option<&'static str>) -> Result<()> {
    let _ = s.set_nodelay(true);
    Box::pin(socket_with_reg(hub, s, json_mode, Principal::Native(token), host, None, z)).await
}

#[cfg(test)]
pub async fn socket_with<S: AsyncRead + AsyncWrite + Unpin + Send>(hub: Arc<Hub>, stream: S, json_mode: bool, principal: Principal, host: String) -> Result<()> {
    Box::pin(socket_with_reg(hub, stream, json_mode, principal, host, None, None)).await
}
/// `socket_with`, its frames compressed with `z` (the browser's socket asks with `z=deflate`).
pub async fn socket_with_z<S: AsyncRead + AsyncWrite + Unpin + Send>(hub: Arc<Hub>, stream: S, json_mode: bool, principal: Principal, host: String, z: Option<&'static str>) -> Result<()> {
    Box::pin(socket_with_reg(hub, stream, json_mode, principal, host, None, z)).await
}

async fn socket_with_reg<S: AsyncRead + AsyncWrite + Unpin + Send>(
    hub: Arc<Hub>,
    stream: S,
    json_mode: bool,
    principal: Principal,
    host: String,
    test_reg: Option<Arc<crate::net::pairing::Registry>>,
    z: Option<&'static str>,
) -> Result<()> {
    let mut cfg = WebSocketConfig::default(); cfg.max_message_size = Some(40 << 20); cfg.max_frame_size = Some(40 << 20); // (images come as base64 in one JSON frame: 4 x 8 MB)
    let (tx, mut rx) = tokio_tungstenite::accept_async_with_config(stream, Some(cfg)).await?.split();
    // every frame after the hello compressed when the client asked for a codec this hub has (docs/PHONE-DATA.md, Compression)
    let mut tx = crate::wire::z::ZSink::new(tx, z);
    let (mut conn, _) = hub.connect(true);
    let mut outbox = hub.attach_as(conn.client, crate::term::frame::Form::Text);
    struct Detach(Arc<Hub>, u64); impl Drop for Detach { fn drop(&mut self) { layout::global(&self.0.cfg.home).forget_client(self.1); self.0.detach(self.1) } }
    let _detach = Detach(hub.clone(), conn.client);
    let browser = match principal {
        Principal::Native(token) => {
            if !hub.admit_blocking(conn.client, token).await { return Ok(()) }
            None
        }
        Principal::Browser { device_id } => {
            let Some(reg) = test_reg.or_else(|| crate::net::start::registry(&hub.cfg.home)) else {
                let _ = tx.send(Message::Close(None)).await; return Ok(())
            };
            if !browser_alive(&hub, &reg, &device_id, conn.client, false).await {
                let _ = tx.send(Message::Close(None)).await; return Ok(())
            }
            Some((device_id, reg))
        }
    };
    // who this connection is for the docking layouts (data/layout.rs): a paired device, a browser device or the hub token
    {
        let reg = crate::net::start::registry(&hub.cfg.home);
        let native = reg.as_ref().and_then(|r| r.device_of(conn.client));
        let device = layout::device_key(native, browser.as_ref().map(|(d, _)| d.as_str()));
        let store = layout::global(&hub.cfg.home);
        store.register_client(conn.client, &device);
        if let Some(r) = &reg { store.prune_to(&r.device_ids(), now_ms()); }
    }
    // `name`: the machine's name (BACKPLANE_NAME, else its host name), for the phone's title instead of the address it was paired at
    static NAME: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();
    let name = NAME.get_or_init(crate::net::botnet::name).await.clone();
    let theme = hub.setting("ui.theme").await.unwrap_or_default();
    let locale = hub.setting("ui.lang").await.unwrap_or_default();
    // Subscribe before taking the hello snapshot so live notice/log changes during setup are never missed.
    let (mut changes, mut frames) = (hub.changed.subscribe(), hub.frames.subscribe());
    let mut seen = hub.store.len();
    let mut wants_sheets = false;
    let mut viewer_thread = String::new();
    // Send the first step immediately, then at most one per thread per
    // 80 ms. Fast batches keep their latest target. No timer when idle.
    let mut activity_due = tokio::time::Instant::now();
    let mut pending_activity = HashMap::<String,Value>::new();
    let mut catching_up = false;
    let (hub_offer, notice, migrating) = if browser.is_some() {
        (String::new(), Value::Null, Value::Null)
    } else {
        let offer = s(&hub.info_arc(), "hub.offer").to_owned();
        (
            offer,
            crate::guard::notice(&crate::guard::status(&hub.cfg.home)),
            crate::import014::phone_state(&hub).await,
        )
    };
    let no_provider = crate::settings::provider_notice::for_hub(&hub).await.map_or(Value::Null, |n| n.json());
    let mut no_provider_sent = no_provider.clone();
    let favorite_models = crate::settings::models::parse_favorite_keys(&hub.setting(crate::settings::models::FAVORITES_KEY).await.unwrap_or_default());
    let streamer = hub.setting("privacy.streamer").await.as_deref() == Some("on");
    let notify_sound = crate::push::sound_on(hub.setting(crate::push::SOUND).await.as_deref());
    let notify_sound_volume = crate::push::sound_volume(hub.setting(crate::push::SOUND_VOLUME).await.as_deref());
    let mut hello = json!({"t":"hello","proto":PROTO,"hub":host,"name":name,"version":hub.cfg.version,"epoch":hub.epoch,"seq":seen,"now":now_ms(),"features":FEATURES,"theme":theme,"locale":locale,"favoriteModels":favorite_models,"hubOffer":hub_offer,"hubBack":s(&hub.info_arc(), "hub.back"),"commands":if browser.is_some() { webpolicy::browser_words(crate::session::composer::words()) } else { crate::session::composer::words() },"notice":notice,"migrating":migrating,"noProvider":no_provider,"streamer":streamer,"notifySound":notify_sound,"notifySoundVolume":notify_sound_volume,"enterprisePolicy":crate::enterprise::policy::state_for(&hub.cfg.home).summary_json()}); if let Some(c) = z { hello["z"] = json!(c) }
    if browser.as_ref().is_some_and(|(id, reg)| reg.browser_machine_setup(id)) {
        hello["features"].as_array_mut().unwrap().push(json!("machineSetupOwner"));
    }
    // the home (feature "home", net/home.rs): where the uberbot lives, as this hub sees it; `k:"home"` pushes follow it on a lists subscription
    let mut home_sent = crate::net::home::now(&hub).await; hello["home"] = home_sent.clone();
    // the bot's presence (feature "presence", net/presence.rs): keys and fields a client says in its own language; `k:"presence"` pushes follow it
    let mut presence_sent = crate::net::presence::now(&hub).await; hello["presence"] = presence_sent.clone();
    // the fleet's versions in one line (feature "fleet", present/fleet.rs): null for one machine; `k:"fleet"` pushes follow it
    let mut fleet_sent = crate::present::fleet::fleet_now(&hub).await; hello["fleet"] = fleet_sent.clone();
    let mut fleet_update_sent = s(&hub.info_arc(), "fleet.update").to_owned();
    // a machine paired since the bot got its home, not yet allowed or put off (feature "secondmachine", present/prompts.rs): the prompt a phone
    // draws in Needs you; null when there is none (or no bot); `k:"secondMachinePrompt"` pushes follow it
    let mut prompt_sent = second_machine_prompt(&hub).await; hello["secondMachinePrompt"] = prompt_sent.clone();
    let mut conflicts_sent = Value::Null;
    if browser.is_none() {
        conflicts_sent = memory_conflicts(&hub).await;
        hello["memoryConflictUid"] = conflicts_sent["memoryConflictUid"].clone();
        hello["memoryConflicts"] = conflicts_sent["memoryConflicts"].clone();
    }
    let offer=json_mode && z==Some("deflate");
    let mut requests=wire::json_patch::History::default();
    let mut sections_sent = wire::bytepatch::Sent::default();
    let mut lists_sent: HashMap<&'static str, wire::bytepatch::Sent> = HashMap::new();
    if offer{hello["jsonPatch"]=json!(1)}
    tx.send(pack(&hello, json_mode)).await?;
    tx.arm(); // the hello went as it is: what follows is compressed (when a codec was chosen)
    let no_provider_now = crate::settings::provider_notice::for_hub(&hub).await.map_or(Value::Null, |n| n.json());
    if no_provider_now != no_provider_sent {
        no_provider_sent = no_provider_now.clone();
        let val = if no_provider_now.is_null() { String::new() } else { no_provider_now.to_string() };
        if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&json!({"t":"info","info":{crate::settings::provider_notice::INFO_KEY:val}}), json_mode)).await? { return Ok(()) }
    }
    let (late_tx, mut late_rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
    // A watch replaces this connection's subscriptions. Running two in
    // parallel lets a slow earlier sheet (or stop) overwrite a later tab.
    let mut watch_tx: Option<tokio::sync::mpsc::Sender<Press>> = None;
    let mut press_tx: Option<tokio::sync::mpsc::Sender<Press>> = None;
    let mut checks_tx: Option<tokio::sync::mpsc::Sender<Press>> = None;
    let mut post_tx: Option<tokio::sync::mpsc::Sender<Press>> = None;
    let mut diff_tx: Option<tokio::sync::mpsc::Sender<Press>> = None;
    let (mut reviews, mut posts, mut diffs) = (Reviews::default(), Reviews::default(), Reviews::default());
    let mut sizes = Sizes::default();
    let mut subs = Subs::default(); subs.live.seen = seen;
    let mut grew = hub.paras.grew.subscribe();
    let mut beat = tokio::time::interval(Duration::from_millis(15000)); beat.tick().await;
    let mut far_beat = tokio::time::interval(Duration::from_millis(2000)); far_beat.tick().await;
    let mut swarm_marks: Option<HashMap<String, String>> = None;
    loop {
        tokio::select! {
            m = rx.next() => {
                let Some(m) = m else { return Ok(()) }; let m = m?;
                if matches!(m, Message::Close(_)) { return Ok(()) }
                let m=match m{
                    Message::Binary(b) if offer && b.first()==Some(&255)=>{
                        let Some(raw)=requests.restore(&b[1..]) else{return Ok(())};
                        let Ok(text)=String::from_utf8(raw) else{return Ok(())};
                        tx.enable_patch();
                        Message::Text(text)
                    }
                    m=>m
                };
                let v = match wire::decode(&m) { None => continue, Some(Err(r)) => { tx.send(pack(&r, json_mode)).await?; continue } Some(Ok(v)) => v };
                let (method, params) = (s(&v, "m"), v.get("p").unwrap_or(&Value::Null));
                let ent_pol = crate::enterprise::policy::state_for(&hub.cfg.home);
                if let Some((ref device_id, ref reg)) = browser {
                    // 1. Check validity without touching idle activity first.
                    if !browser_alive(&hub, reg, device_id, conn.client, false).await { let _ = tx.send(Message::Close(None)).await; return Ok(()) }
                    // 2. Enforce browser allow-list AND Enterprise policy before recording any activity.
                    match webpolicy::authorize_with_enterprise(true, method, params, &ent_pol) {
                        Err(denial) => {
                            tx.send(pack(&json!({"t":"reply","id":v["id"],"ok":false,"error":denial.message,"errorCode":denial.code}), json_mode)).await?;
                            continue
                        }
                        Ok(webpolicy::Policy::MachineSetup) => {
                            let allowed = || reg.browser_machine_setup(device_id);
                            let result = if allowed() {
                                crate::net::machinesetup::request(&hub, method, params, allowed).await
                            } else { Err("Machines setup requires owner approval for this browser".into()) };
                            let reply = match result {
                                Ok(data) if allowed() => json!({"t":"reply","id":v["id"],"ok":true,"result":data}),
                                Err(e) => err_reply(v["id"].clone(), json!(e)),
                                _ => err_reply(v["id"].clone(), json!("Machines access was removed")),
                            };
                            if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&reply, json_mode)).await? { return Ok(()) }
                            continue
                        }
                        Ok(webpolicy::Policy::Devices) => {
                            let page = crate::net::devicespage::browser_page(reg, device_id);
                            let reply = pack(&json!({"t":"reply","id":v["id"],"ok":true,"result":page}), json_mode);
                            if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, reply).await? { return Ok(()) }
                            continue
                        }
                        Ok(webpolicy::Policy::Denied) => {
                            tx.send(pack(&json!({"t":"reply","id":v["id"],"ok":false,"error":"not allowed for browser"}), json_mode)).await?;
                            continue
                        }
                        Ok(webpolicy::Policy::Activity) => {
                            if !browser_alive(&hub, reg, device_id, conn.client, true).await {
                                let _ = tx.send(Message::Close(None)).await; return Ok(())
                            }
                        }
                        Ok(webpolicy::Policy::Passive) => {}
                    }
                } else if let Err(denial) = webpolicy::authorize_with_enterprise(false, method, params, &ent_pol) {
                    tx.send(pack(&json!({"t":"reply","id":v["id"],"ok":false,"error":denial.message,"errorCode":denial.code}), json_mode)).await?;
                    continue
                }
                // Opt in per watch. Clients predating this field keep their old frame set.
                if method == "viewer.watch" {
                    wants_sheets = params["sheets"] == true;
                    viewer_thread = if s(params,"kind").is_empty() { String::new() } else { s(params,"thread").to_owned() };
                }
                let watch = matches!(method, "viewer.watch" | "viewer.resync" | "viewer.compare");
                let checks = is_checks(method, params);
                let (post, diff) = (is_post(method), is_diff(method, params));
                if watch || checks || post || diff || is_press(method, params) {
                    let lane = if watch { &mut watch_tx } else if checks { &mut checks_tx } else if post { &mut post_tx } else if diff { &mut diff_tx } else { &mut press_tx };
                    let q = lane.get_or_insert_with(|| {
                        let (q, rx) = tokio::sync::mpsc::channel(PRESSES);
                        tokio::spawn(ordered_calls(hub.clone(), conn.asker(), browser.is_some(), rx, late_tx.clone())); q
                    });
                    let after = if checks { reviews.next(s(params, "thread")) } else if post { posts.next(s(params, "room")) } else if diff { diffs.next(s(params, "thread")) } else { After::default() };
                    if q.send((v["id"].clone(), method.to_string(), params.clone(), after)).await.is_ok() { continue }
                }
                posts_before(&hub, &mut posts, method, s(params, "thread")).await.turn().await;
                if behind_diffs(method, params) { diffs.all().turn().await }
                if is_tick(method, params) {
                    let after = reviews.next(s(params, "thread"));
                    if !after.before.is_empty() {
                        // a lane for this one; it is ticked also when the phone has left
                        let (q, rx) = tokio::sync::mpsc::channel(1); let _ = q.try_send((v["id"].clone(), method.to_string(), params.clone(), after));
                        tokio::spawn(ordered_calls(hub.clone(), conn.asker(), browser.is_some(), rx, late_tx.clone())); continue
                    }
                }
                if waits_far(&v) {
                    let is_browser = browser.is_some();
                    let (hub, late, id, m, p) = (hub.clone(), late_tx.clone(), v["id"].clone(), v["m"].as_str().unwrap_or("").to_string(), v.get("p").cloned().unwrap_or(Value::Null));
                    let mut c2 = Conn { local_view_socket: false, sent: vec![], client: conn.client, gen: conn.gen.clone(), view_id: String::new(), target: Value::Null, cbor: false, lastrev: 0 };
                    let (typing, size) = (m == "term.write", (m == "term.resize").then(|| sizes.next(s(&p, "key"))));
                    let mut run = Box::pin(async move {
                        let out = wire::beside::answered(id.clone(), async {
                            let res = match (term::far_wait(&m, &p), &size) {
                                (true, Some(size)) => size.set(term::far_call(&hub, c2.client, &m, &p)).await,
                                (true, None) => term::far_call(&hub, c2.client, &m, &p).await,
                                _ => call(&hub, &mut c2, &m, &p, is_browser).await };
                            vec![rpc_reply(id, res)]
                        }).await;
                        for r in out { let _ = late.send(r); }
                    });
                    // Keys take their place in the terminal's text when this first runs (net/rpc.rs `type_in`), before it waits for anything. That is done here, in
                    // the order they came: tasks start in any order, and "echo" arrived as "ecoh".
                    if typing && std::future::poll_fn(|cx| std::task::Poll::Ready(std::future::Future::poll(run.as_mut(), cx).is_ready())).await { continue }
                    tokio::spawn(run);
                    continue
                }
                if method == "sidebar.sections" {
                    let msg = match sidebar_sections_cached_at(&hub, params, crate::hub::now_ms() / 1000) {
                        // a phone that names the reply it holds (`have`, "" for none) gets what changed in it, where this connection was sent that one
                        Ok(entry) => match params["have"].as_str().filter(|_| json_mode).and_then(|have| sections_sent.patch(have, entry.json().clone())) {
                            Some(patch) => reply_text(&v["id"], &patch),
                            None => pack_reply_cached(&v["id"], &entry, json_mode),
                        },
                        Err(e) => pack(&err_reply(v["id"].clone(), e), json_mode),
                    };
                    if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, msg).await? { return Ok(()) }
                    continue
                }
                let r = handle_for_boxed(&hub, &mut conn, &mut subs, &v, browser.is_some()).await;
                let msg = match patched(method).zip(params["have"].as_str()).filter(|_| json_mode && r["ok"] == true) {
                    Some((list, have)) => {
                        let text: Arc<str> = r["result"].to_string().into();
                        let patch = lists_sent.entry(list).or_default().patch(have, text.clone());
                        reply_text(&v["id"], patch.as_deref().unwrap_or(&text))
                    }
                    None => pack(&r, json_mode),
                };
                if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, msg).await? { return Ok(()) }
                if method == "bots.list" && r["ok"] == true {
                    let mut seen = HashSet::new();
                    subs.pending_crew = r["result"]["bots"].as_array().into_iter().flatten()
                        .map(|b| s(b, "thread")).filter(|id| !id.is_empty() && seen.insert(*id))
                        .map(str::to_owned).collect();
                }
                if !subs.pending_crew.is_empty() && r["ok"] == true && matches!(method, "bots.list" | "shell.sync" | "subscribe") && !subs.lists().is_empty() {
                    let ids = std::mem::take(&mut subs.pending_crew);
                    for frame in crew_pushes(&hub, &mut subs, &ids).await {
                        if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&frame, json_mode)).await? { return Ok(()) }
                    }
                }
            }
            r = late_rx.recv() => {
                if let Some(r) = r {
                    if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&r, json_mode)).await? { return Ok(()) }
                }
            }
            // A backlog belongs to this socket. Re-enter select between pages so
            // inbound requests and heartbeats can run without waking every client.
            n = async { if catching_up { Ok(0) } else { changes.recv().await } } => {
                if let Err(tokio::sync::broadcast::error::RecvError::Closed) = n { return Ok(()) }
                let mut len = hub.store.len();
                // the log is written a moment before the model has it, and only then is it known which paragraphs a message took
                if subs.live.any() { len = len.min(hub.model().await.lines as usize) }
                let mut sent = false;
                if len > seen {
                    let lines = hub.store.range(seen, len.min(seen + 2000))?;
                    anyhow::ensure!(!lines.is_empty(), "data log made no progress at {seen} of {len}");
                    if streamer_changed(&lines) {
                        let on = hub.setting("privacy.streamer").await.as_deref() == Some("on");
                        let f = json!({"t":"streamer","on":on});
                        if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&f, json_mode)).await? { return Ok(()) }
                    }
                    let mut pushes = deltas(&hub, seen, &lines, &mut subs).await;
                    seen += lines.len(); subs.live.seen = seen;
                    pushes.extend(subs.live.gone(&hub, seen));
                    let inv_changed = lines.iter().any(|l| l.contains("\"accounts.inventory\""));
                    let home_changed = lines.iter().any(|l| l.contains("\"home.moving\"") || l.contains("\"home.at\""));
                    for mut f in pushes {
                        if let Some(obj) = f.as_object_mut() { obj.insert("seq".into(), json!(seen)); }
                        if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&f, json_mode)).await? { return Ok(()) }
                        sent = true;
                    }
                    if home_changed && !subs.lists().is_empty() {
                        { let pr = crate::net::presence::now(&hub).await; if pr != presence_sent { presence_sent = pr.clone(); for sub in subs.lists() { if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&d(sub, "presence", json!({"presence": pr})), json_mode)).await? { return Ok(()) } } } }
                        let h = crate::net::home::now(&hub).await;
                        if h != home_sent {
                            home_sent = h.clone();
                            for sub in subs.lists() {
                                if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&d(sub, "home", json!({"home": h})), json_mode)).await? { return Ok(()) }
                            }
                            sent = true;
                        }
                    }
                    if inv_changed {
                        let cur = crate::settings::provider_notice::for_hub(&hub).await.map_or(Value::Null, |n| n.json());
                        if cur != no_provider_sent {
                            no_provider_sent = cur.clone();
                            let val = if cur.is_null() { String::new() } else { cur.to_string() };
                            if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&json!({"t":"info","info":{crate::settings::provider_notice::INFO_KEY:val}}), json_mode)).await? { return Ok(()) }
                            sent = true;
                        }
                    }
                }
                if !sent {
                    if let Some((ref device_id, ref reg)) = browser {
                        if !browser_alive(&hub, reg, device_id, conn.client, false).await { let _ = tx.send(Message::Close(None)).await; return Ok(()) }
                    }
                }
                catching_up = len > seen;
            }
            _ = tokio::time::sleep_until(activity_due), if !pending_activity.is_empty() => {
                activity_due = tokio::time::Instant::now() + Duration::from_millis(80);
                for (th, f) in std::mem::take(&mut pending_activity) {
                    if let Some(p) = viewer_activity(&f, &viewer_thread, subs.watches(&th)) {
                        if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&p, json_mode)).await? { return Ok(()) }
                    }
                }
            }
            f = frames.recv() => {
                if let Ok(f) = f {
                    // a thread's memory progress moved (bots/recall/progress.rs), with no line in the log: its row again, with `memory`
                    if f["t"] == "memory" { for p in memory_pushes(&hub, s(&f, "thread"), &subs).await {
                        if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&p, json_mode)).await? { return Ok(()) }
                    } }
                    if f["t"] == "viewer.agent_activity" {
                        let th = s(&f, "thread");
                        if viewer_thread == th || subs.watches(th) { pending_activity.insert(th.to_owned(), f); }
                        continue
                    }
                    for p in live_pushes(&f, &subs) {
                        if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&p, json_mode)).await? { return Ok(()) }
                    }
                }
            }
            // the finished paragraphs of a reply being written, for the subscriptions that asked (data/live.rs)
            g = grew.recv() => match g {
                Ok(th) => subs.live.grew(Some(&th)),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => subs.live.grew(None),
                Err(_) => return Ok(()),
            },
            _ = subs.live.wait() => for p in subs.live.pushes(&hub).await {
                if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&p, json_mode)).await? { return Ok(()) }
            },
            o = outbox.recv() => { let Some(o) = o else { return Ok(()) };
                match o { Out::Close => { if browser.is_some() { let _ = tx.send(Message::Close(None)).await; } return Ok(()) }
                    // a viewer's plot frames (binary CBOR) and its small announcements; anything else the hub pushes is for the other clients
                    Out::Raw(b) => if ext::wants_raw(&b) {
                        if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, Message::Binary(b.into())).await? { return Ok(()) }
                    },
                    // a terminal this socket watches: its bytes and where they start (data/term.rs)
                    Out::Value(v) if v["t"] == "term" => if let Some(f) = term::push_of(&subs.terms, &v) {
                        if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&f, json_mode)).await? { return Ok(()) }
                    },
                    // hub info (set_info): what a phone draws of it (phone_info), as `{"t":"info","info":{...}}`
                    Out::Value(v) if v["t"] == "info" => {
                        if v["info"].get("home.move").is_some() && !subs.lists().is_empty() {
                            { let pr = crate::net::presence::now(&hub).await; if pr != presence_sent { presence_sent = pr.clone(); for sub in subs.lists() { if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&d(sub, "presence", json!({"presence": pr})), json_mode)).await? { return Ok(()) } } } }
                            let h = crate::net::home::now(&hub).await;
                            if h != home_sent {
                                home_sent = h.clone();
                                for sub in subs.lists() {
                                    if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&d(sub, "home", json!({"home": h})), json_mode)).await? { return Ok(()) }
                                }
                            }
                        }
                        let pane = subs.browser_info(&v["info"]);
                        if pane.as_object().is_some_and(|m| !m.is_empty()) {
                            let frame = json!({"t":"info","info":pane});
                            if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&frame, json_mode)).await? { return Ok(()) }
                        }
                        // `hub.notice` is hello's `notice` as it changes; a browser is not told it there either
                        if let Some(f) = phone_info_frame(&v).filter(|f| browser.is_none() || f["info"].as_object().is_some_and(|m| m.keys().any(|k| k != "hub.notice"))) {
                            if let Some(raw) = f["info"].get(crate::settings::provider_notice::INFO_KEY) {
                                no_provider_sent = raw.as_str().and_then(|s| if s.is_empty() { None } else { serde_json::from_str(s).ok() }).unwrap_or(Value::Null);
                            }
                            if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&f, json_mode)).await? { return Ok(()) }
                        }
                    },
                    Out::Value(v) => if ext::wants_value(&v, wants_sheets) {
                        // a plot's "none" is binary like the plots (one decoder in the app); a browser frame's announcement is JSON
                        let frame = if v["t"] == "plot" { Message::Binary(ext::plot_none(&v, browser.is_some()).into()) } else { pack(&v, json_mode) };
                        if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, frame).await? { return Ok(()) }
                    } } }
            _ = far_beat.tick() => { if !subs.lists().is_empty() {
                if browser.is_none() {
                    let snapshot = memory_conflicts(&hub).await;
                    if snapshot != conflicts_sent {
                        conflicts_sent = snapshot;
                        for sub in subs.lists() {
                            let frame = d(sub, "memoryConflicts", json!({
                                "memoryConflictUid": conflicts_sent["memoryConflictUid"],
                                "memoryConflicts": conflicts_sent["memoryConflicts"],
                            }));
                            if !send_frame(&mut tx, &hub, None, conn.client, pack(&frame, json_mode)).await? { return Ok(()) }
                        }
                    }
                }
                { let sm = second_machine_prompt(&hub).await; if sm != prompt_sent { prompt_sent = sm.clone(); for sub in subs.lists() { if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&d(sub, "secondMachinePrompt", json!({"secondMachinePrompt": sm})), json_mode)).await? { return Ok(()) } } } }
                { let fl = crate::present::fleet::fleet_now(&hub).await; if fl != fleet_sent { fleet_sent = fl.clone(); for sub in subs.lists() { if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&d(sub, "fleet", json!({"fleet": fl})), json_mode)).await? { return Ok(()) } } } }
                let update = changed_fleet_update(&hub.info_arc(), &mut fleet_update_sent);
                if let Some(st) = update {
                    for sub in subs.lists() {
                        if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&d(sub, "fleet.update", json!({"state": st})), json_mode)).await? { return Ok(()) }
                    }
                }
                { let pr = crate::net::presence::now(&hub).await; if pr != presence_sent { presence_sent = pr.clone(); for sub in subs.lists() { if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&d(sub, "presence", json!({"presence": pr})), json_mode)).await? { return Ok(()) } } } }
                let h = crate::net::home::now(&hub).await;
                if h != home_sent { home_sent = h.clone(); for sub in subs.lists() { if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&d(sub, "home", json!({"home": h})), json_mode)).await? { return Ok(()) } } }
                // a swarm's other machine went away or came back: no log line here says so, so its board is read again (`swarm.get`) as after a post
                if let Some(b) = crate::bots::api::of(&hub) { let now = b.x_marks().await;
                    if let Some(before) = &swarm_marks { for (r, m) in &now { if before.get(r) != Some(m) { for sub in subs.lists() { if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&d(sub, "swarm", json!({"room": r})), json_mode)).await? { return Ok(()) } } } } }
                    swarm_marks = Some(now); }
            }
            if !subs.subs.is_empty() {
                for f in far_pushes(&hub, &mut subs).await {
                    if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&f, json_mode)).await? { return Ok(()) }
                }
            } }
            _ = beat.tick() => {
                if !send_frame(&mut tx, &hub, browser.as_ref(), conn.client, pack(&json!({"t":"hb"}), json_mode)).await? { return Ok(()) }
            }
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::{bot_said, bot_streams, test_bot};

