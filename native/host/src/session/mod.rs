//! Views: what a native client asks for with `view.open`, `view.update`, `view.action` and `view.page`, and how the
//! reply is made (window from the Rust index, picture from the presenter, keyed delta, segmentation). Lane
//! parity-session owns this directory. 0.14's `view.search`, `view.message` and `view.cancel` are retired: no client sends them (search is
//! `thread.search`/`thread.find` here and data/1 `search`/`find`, a newer query replacing an older one; no message row is ever cut), so they
//! answer INVALID_REQUEST like any method a view does not have. `start` is called once from `main`.
use crate::hub::{error, now_ms, Conn, Hub};
use serde_json::{json, Map, Value};
use std::sync::Arc;

mod actor;
pub mod search;
pub mod slash_args;
pub mod msgdel;
pub mod index;
#[allow(dead_code)] pub mod composer;
#[allow(dead_code)] pub mod dispatch;
#[allow(dead_code)] pub mod patch;
#[allow(dead_code)] pub mod select;
#[allow(dead_code)] pub mod slash;
pub mod thread_actions;
pub mod pages;
pub mod event_type;
pub use event_type::event_type;
#[cfg(test)] pub use actor::set_target_for_test;
pub use actor::{target_thread, begin_watch, finish_watch, forget, is_job, record_answer, record_read, record_read_bound, record_reply, record_reply_bound, record_reply_bound_m, replied, replied_late, take_reads};
/// Registers this lane's handlers: `thread.search`, `thread.find`, `composer.popup` (sub-ms sigil/slash completion), and message delete, and starts their index (index.rs).
pub fn start(hub: &Arc<Hub>) {
    index::start(&hub.store);
    hub.register_rpc(Arc::new(search::Search));
    hub.register_rpc(Arc::new(msgdel::MsgDelete));
    hub.register_rpc(Arc::new(ComposerPopup));
}

/// Sub-millisecond composer sigil/slash popup RPC (`composer.popup {thread, draft, caret, seq}` -> `{thread, draft, caret, seq, skills}`):
/// bypasses full `view.action("draft")` presentation (`NativeSidebar`, `window_for`, `thread_object_checked`, `delta_reply`) so GPUI sigil popups open in < 1 ms.
pub struct ComposerPopup;
impl crate::api::RpcHandler for ComposerPopup {
    fn methods(&self) -> &'static [&'static str] { &["composer.popup", "composer.spawn"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a crate::api::Caller, id: &'a Value, _method: &'a str, p: &'a Value) -> crate::api::Fut<'a, Vec<Value>> {
        Box::pin(async move {
            if _method == "composer.spawn" {
                crate::data::positional::desktop(hub.clone(), _who, id.clone(), p.clone());
                return vec![];
            }
            let thread = p["thread"].as_str().unwrap_or("").to_string();
            let draft = p["draft"].as_str().unwrap_or("").to_string();
            let raw_caret = p["caret"].as_u64().map(|n| n as usize).unwrap_or(draft.len());
            let caret = slash::clamp_caret(&draft, raw_caret);
            let seq = p["seq"].as_u64().unwrap_or(0);
            let mut position = crate::data::positional::popup(hub, &thread, &draft, caret).await.unwrap_or(Value::Null);
            let skills = if position.is_object() && position["mentions"] != true { position["items"].take() } else { crate::statehost::policies().and_then(|pol| {
                pol.with_state(|st| {
                    let claude = st.threads.get(&thread).is_none_or(|t| t.provider == "claude");
                    if slash::typing_at(&draft, caret) {
                        composer::slash_rows_at(claude, &draft, caret)
                    } else {
                        Value::Array(composer::mention::rows_at(st, &thread, &draft, caret))
                    }
                })
            }).unwrap_or_else(|| Value::Array(vec![])) };
            vec![json!({"t":"reply","id":id,"ok":true,"result":{"thread":thread,"draft":draft,"caret":caret,"seq":seq,"skills":skills,"position":position}})]
        })
    }
}

pub const REPLY_BYTES: usize = 262144;
pub const CONTROL_CHARS: usize = 32768 / 6; // core Part.take(text, 32768): left / 6 characters a part
pub const CONTROL_ID_FLOOR: u64 = 1 << 47;   // Wire.control.id: view request ids are above 2^47
/// The bodies a connection's keyed deltas may start from (delta.rs): the newest first, kept across view.open so a thread switch is ops from the last picture, and enough
/// that a client offering the body it last drew of this target (not just its newest) still finds it.
pub const SENT_KEEP: usize = 16;
const COLD_BODY_BYTES: usize = 1 << 20;

use crate::hub::{Picture, SentBody, SentPicture};

// The private fields change with each request. The large shared fields
// already have compact, immutable storage. Preserve their IDs, including
// across an A -> B -> A transition and a stale pipelined offer.
struct Frozen {
    body: Box<[u8]>,
    snap: Option<Arc<crate::present::screen::SnapFields>>,
    snap_bots_in_body: bool,
    inv_id: u64,
    picker_agents: Option<(u64, Arc<Value>)>,
    entries: Option<crate::presenter::DeferredEntries>,
    viewer_mech: Option<crate::presenter::DeferredViewerMech>,
    project_page: Option<(u64, Arc<Value>)>,
    window: Option<Arc<Value>>,
}

type Freeze = std::sync::LazyLock<Option<Frozen>, Box<dyn FnOnce() -> Option<Frozen> + Send>>;
pub struct Archive {
    bytes: usize,
    frozen: Arc<Freeze>,
}

/// Cache `frame_bytes` for immutable shared `Arc<Value>` payloads (`picker_agents`,
/// `viewer_mech`, `project_page`) so `demote()` does not recursively walk them on
/// every `view.update` tick. Uses a fixed-size ring buffer (0 heap allocations).
fn cached_arc_frame_bytes(id: u64, v: &Arc<Value>) -> usize {
    const CAP: usize = 32;
    static CACHE: std::sync::Mutex<([(usize, u64, usize); CAP], usize)> =
        std::sync::Mutex::new(([(0, 0, 0); CAP], 0));
    let ptr = Arc::as_ptr(v) as usize;
    {
        let g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&(_, _, bytes)) = g.0.iter().find(|&&(p, i, _)| p == ptr && i == id) {
            return bytes;
        }
    }
    let bytes = crate::hub::frame_bytes(v);
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if !g.0.iter().any(|&(p, i, _)| p == ptr && i == id) {
        let slot = g.1 % CAP;
        g.0[slot] = (ptr, id, bytes);
        g.1 = g.1.wrapping_add(1);
    }
    bytes
}

impl SentPicture {
    fn freeze(self) -> Option<Frozen> {
        let bytes = crate::cbor::encode(&self.body);
        if bytes.len() > crate::cbor::MAX_FRAME { return None; }
        Some(Frozen {
            body: bytes.into_boxed_slice(),
            snap: self.snap,
            inv_id: self.inv_id,
            snap_bots_in_body: self.snap_bots_in_body,
            picker_agents: self.picker_agents,
            entries: self.thread_entries,
            viewer_mech: self.viewer_mech,
            project_page: self.project_page,
            window: self.window,
        })
    }

    fn thaw(archive: &Archive) -> Option<Self> {
        let old = archive.frozen.as_ref().as_ref()?;
        Some(Self {
            body: crate::cbor::decode(&old.body).ok()?,
            snap: old.snap.clone(),
            snap_bots_in_body: old.snap_bots_in_body,
            inv_id: old.inv_id,
            picker_agents: old.picker_agents.clone(),
            thread_entries: old.entries.clone(),
            viewer_mech: old.viewer_mech.clone(),
            project_page: old.project_page.clone(),
            window: old.window.clone(),
        })
    }
}

fn demote(old: Box<SentPicture>) -> Option<Picture> {
    // Charge once, before scheduling. Count even shared payloads against
    // each token so a detached revision cannot silently pin a large tree.
    let private = crate::hub::frame_bytes(&old.body);
    let bytes = private + 256
        + old.snap.as_ref().map_or(0, |s| s.bytes())
        + old.thread_entries.as_ref().map_or(0, |e| e.base.bytes() +
            e.tail.iter().map(|v| crate::json_budget::weight(v)).sum::<usize>())
        + old.picker_agents.as_ref().map_or(0, |(id, a)| cached_arc_frame_bytes(*id, a))
        + old.viewer_mech.as_ref().map_or(0, |m| cached_arc_frame_bytes(m.id, &m.value))
        + old.project_page.as_ref().map_or(0, |(id, p)| cached_arc_frame_bytes(*id, p))
        + old.window.as_ref().map_or(0, |w| cached_arc_frame_bytes(Arc::as_ptr(w) as u64, w));
    if bytes > COLD_BODY_BYTES {
        crate::present::screen::drop_off_thread(old);
        return None;
    }
    if private <= 8192 {
        let expanded = crate::json_budget::weight(&old.body);
        // A short serialized object can still have many tiny nodes.
        let charge = bytes - private + expanded;
        if expanded <= 32 << 10 && charge <= COLD_BODY_BYTES {
            return Some(Picture::Shell(old, charge));
        }
    }
    // If the client beats the blocking pool, force the same initializer.
    // No second copy and no wait for a scheduled task that may not run.
    let frozen: Arc<Freeze> = Arc::new(std::sync::LazyLock::new(Box::new(move || old.freeze())));
    if let Ok(h) = tokio::runtime::Handle::try_current() {
        let worker = frozen.clone();
        #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
        let pending = crate::memory_bench::Pending::new();
        h.spawn_blocking(move || {
            std::sync::LazyLock::force(&worker);
            drop(worker);
            #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
            drop(pending);
        });
    } else {
        std::sync::LazyLock::force(&frozen);
    }
    Some(Picture::Previous(Box::new(Archive { bytes, frozen })))
}

fn keep_sent(sent: &mut Vec<SentBody>, newest: SentBody, offered: &str) {
    use crate::present::screen::drop_off_thread;
    if let Some(i) = sent.iter().position(|s| s.token == newest.token) {
        drop_off_thread(sent.remove(i));
    }
    let alternating = sent.iter().skip(1).any(|s| s.token == offered);
    sent.insert(0, newest);
    let warm = if alternating && matches!(sent.get(1).map(|s| &s.picture), Some(Picture::Current(_))) { 2 } else { 1 };
    let mut bytes = 0;
    let mut i = warm;
    while i < sent.len().min(SENT_KEEP) {
        if matches!(sent[i].picture, Picture::Current(_)) {
            let SentBody { token, picture: Picture::Current(old) } = sent.remove(i) else { unreachable!() };
            let Some(picture) = demote(old) else { break };
            sent.insert(i, SentBody { token, picture });
        }
        bytes += match &sent[i].picture {
            Picture::Previous(data) => data.bytes,
            Picture::Shell(_, charge) => *charge,
            Picture::Current(_) => unreachable!(),
        };
        if bytes > COLD_BODY_BYTES { break; }
        i += 1;
    }
    if i < sent.len() { drop_off_thread(sent.split_off(i)); }
    crate::present::screen::trim_when_idle();
}

#[test]
fn compact_bases_round_trip_and_hold_eight_targets() {
    assert!(std::mem::size_of::<SentBody>() <= 232);
    let body = json!({"shown":{"thread":{"entries":[{"id":"a","text":"🧩"}]}},"window":{"older":"cursor"}});
    let mut sent = Vec::new();
    for i in 1..=16 {
        let picture = SentPicture { body: body.clone(), snap: None, snap_bots_in_body: false,
            inv_id: 0, picker_agents: None, thread_entries: None, viewer_mech: None, project_page: None, window: None };
        keep_sent(&mut sent, SentBody { token: i.to_string(), picture: Picture::Current(Box::new(picture)) }, "");
    }
    assert_eq!(sent.len(), SENT_KEEP);
    for item in sent.iter().skip(1) {
        let Picture::Shell(saved, bytes) = &item.picture else { panic!() };
        assert_eq!(saved.body, body);
        assert!(*bytes >= crate::json_budget::weight(&body));
    }
}

#[test]
fn large_private_shell_round_trips_through_archive() {
    let body = json!({"shown":{"text":"🧩".repeat(4096)}});
    let pa = Arc::new(json!({"claude":{"ok":true}}));
    let picture = SentPicture { body: body.clone(), snap: None, snap_bots_in_body: false,
        inv_id: 0, picker_agents: Some((7, pa.clone())), thread_entries: None, viewer_mech: None, project_page: None, window: None };
    let Some(Picture::Previous(saved)) = demote(Box::new(picture)) else { panic!() };
    let thawed = SentPicture::thaw(&saved).unwrap();
    assert_eq!(thawed.body, body);
    assert_eq!(thawed.picker_agents.as_ref().map(|(id, _)| *id), Some(7));
    assert!(Arc::ptr_eq(&thawed.picker_agents.unwrap().1, &pa));

    // Small private shell with picker_agents stays in Picture::Shell (no CBOR freeze/thaw)
    let small_body = json!({"shown":{"thread":{"id":"t1","pickerAgents":null}}});
    let small_pic = SentPicture { body: small_body.clone(), snap: None, snap_bots_in_body: false,
        inv_id: 0, picker_agents: Some((7, pa.clone())), thread_entries: None, viewer_mech: None, project_page: None, window: None };
    let Some(Picture::Shell(shell, _)) = demote(Box::new(small_pic)) else { panic!("expected Picture::Shell") };
    assert_eq!(shell.body, small_body);
    assert!(Arc::ptr_eq(&shell.picker_agents.unwrap().1, &pa));
}

#[test]
fn returning_to_an_older_base_keeps_two_hot_then_demotes_on_forward_progress() {
    let mut sent = Vec::new();
    for (i, offered) in ["", "1", "1", "2", "4"].into_iter().enumerate() {
        let picture = SentPicture { body: json!({"x":i}), snap: None, snap_bots_in_body: false,
            inv_id: 0, picker_agents: None, thread_entries: None, viewer_mech: None, project_page: None, window: None };
        keep_sent(&mut sent, SentBody { token: (i+1).to_string(), picture: Picture::Current(Box::new(picture)) }, offered);
        assert_eq!(sent.iter().filter(|s| matches!(s.picture, Picture::Current(_))).count(),
            if i == 2 || i == 3 { 2 } else { 1 });
        assert_eq!(sent.len(), i+1);
    }
}

#[test]
fn evicted_delta_token_recovers_a_complete_picture() {
    let mut conn = Conn {
        local_view_socket: false, sent: Vec::new(), client: 0, gen: "1".into(),
        view_id: String::new(), target: Value::Null, cbor: true, lastrev: 0,
    };
    let reply = |c: &mut Conn, rev, token: &str, text: &str| {
        let p = json!({"requestRevision":rev, "viewDelta":{"version":1,"token":token}});
        let result = json!({"remoteReady":true,"shown":{"text":text},"window":{"older":"cursor"}});
        Hub::delta_reply(c, &p, result, None, false, 0, None, None, None, None, None)
    };
    let large = "x".repeat(COLD_BODY_BYTES);
    assert_eq!(reply(&mut conn, 1, "", &large)["shown"]["text"], large);
    assert_eq!(reply(&mut conn, 2, "1", "next")["viewDelta"]["base"], "1");
    assert_eq!(conn.sent.len(), 1);
    let full = reply(&mut conn, 3, "1", "full");
    assert_eq!(full["shown"]["text"], "full");
    assert_eq!(full["window"]["older"], "cursor");
    assert_eq!(full["viewDelta"]["token"], "3");
}

fn empty_window() -> Value { json!({"contextMessages":[],"messageIds":[],"historyUnits":[],"partial":[],"ids":[],"anchor":{"id":"","offset":0},"older":"","olderNext":"","hasMore":false,"remaining":0,"newer":0,"total":0}) }
fn within(s: &str, n: usize) -> bool { s.len() <= n }
/// view.page's cursor ({version, epoch, target, query, before}, as an object or its JSON text): the ordinal to page before.
fn page_before(p: &Value) -> u64 {
    let c = match &p["cursor"] { Value::String(t) => serde_json::from_str::<Value>(t).unwrap_or(Value::Null), v => v.clone() };
    match &c["before"] { Value::String(t) => t.parse().unwrap_or(0), v => v.as_u64().unwrap_or(0) }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WindowPageKey {
    store_path: std::path::PathBuf,
    thread: String,
    before: u64,
    bot: bool,
    epoch: String,
    target_kind: String,
    target_id: String,
    anchor_id: String,
    anchor_offset: Option<u64>,
    stamp: crate::model::ThreadPageStamp,
}

// Preserve identity while a request is in flight, without permanently
// retaining expanded window and page trees. Upgrade after releasing the LRU lock.
struct WindowValue {
    live: std::sync::Mutex<std::sync::Weak<Value>>,
    packed: crate::retained::Packed,
}

impl WindowValue {
    fn pair(a: &Arc<Value>, a_expanded: usize, b: &Arc<Value>, b_expanded: usize) -> (Self, Self) {
        let (pa, pb) = crate::retained::Packed::from_arc_pair_async(
            Arc::clone(a),
            (a_expanded / 3).max(64).min(a_expanded),
            Arc::clone(b),
            (b_expanded / 3).max(64).min(b_expanded),
        );
        (
            Self { live: std::sync::Mutex::new(Arc::downgrade(a)), packed: pa },
            Self { live: std::sync::Mutex::new(Arc::downgrade(b)), packed: pb },
        )
    }
    fn try_load_hot(&self) -> Option<Arc<Value>> {
        self.live.lock().unwrap_or_else(|e| e.into_inner()).upgrade()
    }
    fn load(&self) -> Arc<Value> {
        let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(value) = live.upgrade() { return value; }
        let value = Arc::new(self.packed.get().into_owned());
        *live = Arc::downgrade(&value);
        value
    }
}

struct CachedWindowPage {
    key: WindowPageKey,
    window: WindowValue,
    page_json: WindowValue,
    window_expanded_bytes: usize,
    expanded_bytes: usize,
    bytes: usize,
    bb: bool,
    fp_bb: bool,
    rows_fp: crate::present::thread::RowsFingerprint,
    page_size: usize,
    fold_boundary: Option<String>,
}

struct WindowForOut {
    window: Arc<Value>,
    page_source: crate::present::thread::CachedPageSource,
    bb: bool,
    fp_bb: bool,
    rows_fp: crate::present::thread::RowsFingerprint,
    page_size: usize,
    fold_boundary: Option<String>,
    sub_log_ready: Option<SubLogSnap>,
}

const WINDOW_PAGE_CACHE_CAP: usize = 96;
const WINDOW_PAGE_BYTES: usize = 2 << 20;

static WINDOW_PAGE_CACHE: std::sync::LazyLock<std::sync::Mutex<Vec<Arc<CachedWindowPage>>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(Vec::with_capacity(WINDOW_PAGE_CACHE_CAP)));

// Keep recent windows from the first use through an immediate return.
// The byte limit bounds expansion during a burst. Idle trim drops this
// second tier without invalidating the compact records.
struct HotWindow {
    source: std::sync::Weak<CachedWindowPage>,
    _window: Arc<Value>,
    _page: Option<Arc<Value>>,
    reused: bool,
    bytes: usize,
}

static HOT_WINDOWS: std::sync::Mutex<Vec<HotWindow>> = std::sync::Mutex::new(Vec::new());
const HOT_WINDOW_BYTES: usize = 1280 << 10;

pub(crate) fn release_hot_windows() {
    let entries = std::mem::take(&mut *HOT_WINDOWS.lock().unwrap_or_else(|e| e.into_inner()));
    drop(entries);
}

fn promote_window(hit: &Arc<CachedWindowPage>, window: &Arc<Value>, page: Option<&Arc<Value>>, reused: bool) {
    let entry_bytes = if page.is_some() { hit.expanded_bytes } else { hit.window_expanded_bytes };
    if entry_bytes > HOT_WINDOW_BYTES || (!reused && entry_bytes > HOT_WINDOW_BYTES * 3 / 4) { return; }
    let mut hot = HOT_WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    let source = Arc::downgrade(hit);
    if let Some(i) = hot.iter().position(|v| v.source.ptr_eq(&source)) {
        let mut item = hot.remove(i);
        item.reused |= reused;
        if let Some(pj) = page {
            if item._page.is_none() {
                item._page = Some(pj.clone());
                item.bytes = hit.expanded_bytes;
            }
        }
        hot.push(item);
        return;
    }
    let mut total = entry_bytes + hot.iter().map(|v| v.bytes).sum::<usize>();
    // Allow immediate A -> B -> A returns, but reserve one quarter for
    // repeat visits. A cold scan cannot fill the entire decoded budget.
    let mut fresh = if reused { 0 } else {
        entry_bytes + hot.iter().filter(|v| !v.reused).map(|v| v.bytes).sum::<usize>()
    };
    let mut old = Vec::new();
    while hot.len() >= 24 || total > HOT_WINDOW_BYTES || fresh > HOT_WINDOW_BYTES * 3 / 4 {
        let index = if fresh > HOT_WINDOW_BYTES * 3 / 4 {
            hot.iter().position(|v| !v.reused).unwrap_or(0)
        } else { 0 };
        let v = hot.remove(index);
        total -= v.bytes;
        if !v.reused { fresh = fresh.saturating_sub(v.bytes); }
        old.push(v);
    }
    hot.push(HotWindow { source, _window: window.clone(), _page: page.cloned(), reused, bytes: entry_bytes });
    drop(hot);
    if !old.is_empty() { crate::present::screen::drop_off_thread(old); }
}

fn promote_window_page(hit: &Arc<CachedWindowPage>, page: &Arc<Value>) {
    if hit.expanded_bytes > HOT_WINDOW_BYTES { return; }
    let mut hot = HOT_WINDOWS.lock().unwrap_or_else(|e| e.into_inner());
    let source = Arc::downgrade(hit);
    if let Some(item) = hot.iter_mut().find(|v| v.source.ptr_eq(&source)) {
        if item._page.is_none() {
            item._page = Some(page.clone());
            item.bytes = hit.expanded_bytes;
        }
    }
}

struct WindowPageKeyRef<'a> {
    store_path: &'a std::path::Path,
    thread: &'a str,
    before: u64,
    bot: bool,
    epoch: &'a str,
    target_kind: &'a str,
    target_id: &'a str,
    anchor_id: &'a str,
    anchor_offset: Option<u64>,
    stamp: crate::model::ThreadPageStamp,
}

impl WindowPageKeyRef<'_> {
    fn matches(&self, k: &WindowPageKey) -> bool {
        k.before == self.before
            && k.bot == self.bot
            && k.anchor_offset == self.anchor_offset
            && k.stamp == self.stamp
            && k.thread == self.thread
            && k.target_id == self.target_id
            && k.target_kind == self.target_kind
            && k.anchor_id == self.anchor_id
            && k.epoch == self.epoch
            && k.store_path.as_path() == self.store_path
    }

    fn to_owned(&self) -> WindowPageKey {
        WindowPageKey {
            store_path: self.store_path.to_path_buf(),
            thread: self.thread.to_string(),
            before: self.before,
            bot: self.bot,
            epoch: self.epoch.to_string(),
            target_kind: self.target_kind.to_string(),
            target_id: self.target_id.to_string(),
            anchor_id: self.anchor_id.to_string(),
            anchor_offset: self.anchor_offset,
            stamp: self.stamp,
        }
    }
}

fn window_page_cache_get(key: &WindowPageKeyRef<'_>) -> Option<Arc<CachedWindowPage>> {
    let mut g = WINDOW_PAGE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let idx = g.iter().position(|e| key.matches(&e.key))?;
    let last = g.len() - 1;
    if idx != last {
        let item = g.remove(idx);
        g.push(item);
    }
    g.last().map(Arc::clone)
}

fn window_page_cache_put(entry: Arc<CachedWindowPage>) {
    let mut g = WINDOW_PAGE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|e| e.key != entry.key);
    if entry.bytes > WINDOW_PAGE_BYTES { return; }
    let mut total = entry.bytes + g.iter().map(|e| e.bytes).sum::<usize>();
    while g.len() >= WINDOW_PAGE_CACHE_CAP || total > WINDOW_PAGE_BYTES {
        total -= g.remove(0).bytes;
    }
    g.push(entry);
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LatestContextKey {
    store_path: std::path::PathBuf,
    thread: String,
    stamp: crate::model::ThreadPageStamp,
    bot: bool,
}

struct LatestContextKeyRef<'a> {
    store_path: &'a std::path::Path,
    thread: &'a str,
    stamp: crate::model::ThreadPageStamp,
    bot: bool,
}

impl LatestContextKeyRef<'_> {
    fn matches(&self, k: &LatestContextKey) -> bool {
        k.bot == self.bot
            && k.stamp == self.stamp
            && k.thread == self.thread
            && k.store_path.as_path() == self.store_path
    }

    fn to_owned(&self) -> LatestContextKey {
        LatestContextKey {
            store_path: self.store_path.to_path_buf(),
            thread: self.thread.to_string(),
            stamp: self.stamp,
            bot: self.bot,
        }
    }
}

const LATEST_CONTEXT_CACHE_CAP: usize = 128;

static LATEST_CONTEXT_CACHE: std::sync::LazyLock<
    std::sync::Mutex<Vec<(LatestContextKey, Arc<Vec<crate::model::Row>>)>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(Vec::with_capacity(LATEST_CONTEXT_CACHE_CAP)));

fn latest_context_cache_get(key: &LatestContextKeyRef<'_>) -> Option<Arc<Vec<crate::model::Row>>> {
    let mut g = LATEST_CONTEXT_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let idx = g.iter().position(|(k, _)| key.matches(k))?;
    let last = g.len() - 1;
    if idx != last {
        let item = g.remove(idx);
        g.push(item);
    }
    g.last().map(|(_, v)| Arc::clone(v))
}

fn latest_context_cache_put(key: LatestContextKey, rows: Arc<Vec<crate::model::Row>>) {
    let mut g = LATEST_CONTEXT_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|(k, _)| *k != key);
    while g.len() >= LATEST_CONTEXT_CACHE_CAP {
        g.remove(0);
    }
    g.push((key, rows));
}

fn pack_latest_context(found_u: Option<crate::model::Row>, found_a: Option<crate::model::Row>) -> Vec<crate::model::Row> {
    let mut out = Vec::with_capacity(2);
    if let Some(u) = found_u { out.push(u); }
    if let Some(a) = found_a { out.push(a); }
    out.sort_by(|a, b| b.seq.cmp(&a.seq));
    out
}

fn hydrate_latest_from_recent(
    store: &crate::store::Store,
    recent_u: &[u32],
    recent_a: &[u32],
    bot: bool,
) -> (Option<crate::model::Row>, Option<crate::model::Row>) {
    let u_take = recent_u.len().min(if bot { 8 } else { 1 });
    let a_take = recent_a.len().min(if bot { 4 } else { 2 });
    if u_take == 0 && a_take == 0 {
        return (None, None);
    }
    let mut ents = Vec::with_capacity(u_take + a_take);
    for &seq in &recent_u[..u_take] { ents.push(crate::model::Ent { seq, ord: 0 }); }
    for &seq in &recent_a[..a_take] { ents.push(crate::model::Ent { seq, ord: 0 }); }
    let mut found_u = None;
    let mut found_a = None;
    if let Ok(rows) = crate::model::hydrate_rows(store, &ents, true) {
        for (i, r) in rows.into_iter().enumerate() {
            if i < u_take {
                if found_u.is_none() && crate::present::window::latest_context_role(&r, bot) == Some(true) {
                    found_u = Some(r);
                }
            } else if found_a.is_none() && crate::present::window::latest_context_role(&r, bot) == Some(false) {
                found_a = Some(r);
            }
        }
    }
    let rem_u = if found_u.is_none() { &recent_u[u_take..] } else { &[] };
    let rem_a = if found_a.is_none() { &recent_a[a_take..] } else { &[] };
    if !rem_u.is_empty() || !rem_a.is_empty() {
        let mut rem_ents = Vec::with_capacity(rem_u.len() + rem_a.len());
        for &seq in rem_u { rem_ents.push(crate::model::Ent { seq, ord: 0 }); }
        for &seq in rem_a { rem_ents.push(crate::model::Ent { seq, ord: 0 }); }
        if let Ok(rows) = crate::model::hydrate_rows(store, &rem_ents, true) {
            for (i, r) in rows.into_iter().enumerate() {
                if i < rem_u.len() {
                    if found_u.is_none() && crate::present::window::latest_context_role(&r, bot) == Some(true) {
                        found_u = Some(r);
                    }
                } else if found_a.is_none() && crate::present::window::latest_context_role(&r, bot) == Some(false) {
                    found_a = Some(r);
                }
            }
        }
    }
    (found_u, found_a)
}

fn scan_latest_context_missing(
    store: &crate::store::Store,
    ents: &[crate::model::Ent],
    bot: bool,
    found_u: &mut Option<crate::model::Row>,
    found_a: &mut Option<crate::model::Row>,
    init_chunk: usize,
) {
    let mut off = 0usize;
    let mut chunk_sz = init_chunk.max(16);
    while off < ents.len() && !(found_u.is_some() && found_a.is_some()) {
        let end = (off + chunk_sz).min(ents.len());
        let Ok(rows) = crate::model::hydrate_rows(store, &ents[off..end], true) else { break };
        for r in rows {
            match crate::present::window::latest_context_role(&r, bot) {
                Some(true) if found_u.is_none() => *found_u = Some(r),
                Some(false) if found_a.is_none() => *found_a = Some(r),
                _ => {}
            }
            if found_u.is_some() && found_a.is_some() {
                return;
            }
        }
        off = end;
        chunk_sz = (chunk_sz * 2).min(1024);
    }
}

struct LatestCtxResolve {
    key: LatestContextKey,
    recent_u: Vec<u32>,
    recent_a: Vec<u32>,
    tail: Option<crate::model::ThreadEntsSnap>,
}

enum LatestCtxPlan {
    None,
    Cached(Arc<Vec<crate::model::Row>>),
    Resolve(Box<LatestCtxResolve>),
}

struct FallbackNeedFull {
    stamp: crate::model::ThreadPageStamp,
    found_u: Option<crate::model::Row>,
    found_a: Option<crate::model::Row>,
    already_checked: usize,
}

enum FallbackCtx {
    Ready(Arc<Vec<crate::model::Row>>),
    NeedFull(Box<FallbackNeedFull>),
}

#[cfg(test)]
pub(crate) fn clear_window_page_cache_for_test() {
    HOT_WINDOWS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    if let Ok(mut g) = WINDOW_PAGE_CACHE.lock() {
        g.clear();
    }
    if let Ok(mut g) = LATEST_CONTEXT_CACHE.lock() {
        g.clear();
    }
}

/// The page as the presenter takes it: the thread's rows as strings (10 cells each) and the counts.
/// Takes `pg` by value to move row Strings directly into `Value::String` without cloning 32-49 message bodies.
fn page_json(thread: &str, before: u64, pg: crate::model::Page) -> Value {
    let boundary = pg.fold_boundary().map(str::to_owned);
    let rows: Vec<Value> = pg.rows.into_iter().map(|r| Value::Array(vec![
        Value::String(r.seq.to_string()),
        Value::String(r.ord.to_string()),
        Value::String(r.id),
        Value::String(r.thread),
        Value::String(r.src),
        Value::String(r.kind.to_string()),
        Value::String(r.role),
        Value::String(r.akind),
        Value::String(r.text),
        Value::String(r.at.to_string()),
    ])).collect();
    let mut m = Map::with_capacity(6);
    m.insert("pageSize".into(), json!(pg.ids.len()));
    if let Some(id) = boundary { m.insert("foldBoundary".into(), Value::String(id)); }
    m.insert("thread".into(), Value::String(thread.to_string()));
    m.insert("before".into(), json!(before));
    m.insert("below".into(), json!(pg.below));
    m.insert("above".into(), json!(pg.above));
    m.insert("rows".into(), Value::Array(rows));
    Value::Object(m)
}

fn target_valid(t: &Value) -> bool {
    let Some(o) = t.as_object() else { return false };
    if o.len() != 2 { return false }
    let (Some(k), Some(i)) = (o.get("kind").and_then(Value::as_str), o.get("id").and_then(Value::as_str)) else { return false };
    within(i, 1024) && ((k == "recent" && i.is_empty()) || (!i.is_empty() && matches!(k, "project" | "thread" | "bot" | "room")))
}

/// The fields of the presenter's params only the hub makes: the thread's `window` and `page` (rows read from the index), `reads` and `local`. A client's own copy would
/// be taken for the hub's (an unported native page for indexed rows), so every one is removed from the request's clone before the hub's go in.
fn design_desktop(local: bool, client: &Value, id: u64) -> Option<u64> {
    (local && client["kind"] == "desktop").then_some(id)
}

const HUB_OWNED_KEYS: &[&str] = &[
    "designDesktop", "window", "page", "reads", "local", "wants", "botPage", "roomPage",
    "subLog", "subView", "liveText", "incoming", "memory", "noOverlay",
];

fn strip_hub_owned(params: &mut Value) {
    if let Some(o) = params.as_object_mut() {
        for &k in HUB_OWNED_KEYS { o.remove(k); }
    }
}

/// Clone incoming view params while skipping hub-owned fields and (when it is an object that
/// `actor::input` will immediately replace) `"session"`, avoiding a redundant deep clone of
/// `session.drafts` + `session.info` on every `view.update`.
fn clone_view_params(p: &Value) -> Value {
    let Some(src) = p.as_object() else { return p.clone() };
    let skip_session = src.get("session").is_some_and(Value::is_object);
    let mut dst = Map::with_capacity(src.len() + 8);
    for (k, v) in src {
        if HUB_OWNED_KEYS.contains(&k.as_str()) { continue; }
        if skip_session && k == "session" { continue; }
        dst.insert(k.clone(), v.clone());
    }
    Value::Object(dst)
}

/// PRESENTER_UNAVAILABLE is retryable on the wire: a target the Rust presenter has not ported (the helper is not running) or a helper that is restarting answers "not yet", never "no"
/// (Hub::error has retryable:false for every code).
/// A refused typed field's name for the log (` field "title"`), never its text: which box the window types into that nothing takes.
fn field_of(params: &Value) -> String { if params["action"] != "bfield" { return String::new() } params["value"].as_str().and_then(|v| v.split_once('\u{1f}')).map(|(n, _)| format!(" field {:?}", n.chars().take(60).collect::<String>())).unwrap_or_default() }
fn unavailable(id: &Value) -> Value { json!({"t":"reply","id":id,"ok":false,"error":{"code":"PRESENTER_UNAVAILABLE","retryable":true,"compatibilityRequired":false}}) }

/// The error a policy reply stands for: `refused` (page action not offered / token not held) is INVALID_REQUEST, `stale` (the target does not exist) STALE_VIEW.
fn policy_error(pol: &Value) -> Option<&'static str> {
    if pol.get("refused") == Some(&json!(true)) { Some("INVALID_REQUEST") } else if pol.get("stale") == Some(&json!(true)) { Some("STALE_VIEW") } else { None }
}

/// Hub.autosettle.read_view: only a rendered `view.open` of a thread that is not a mirror marks its newest reply read (view.update polls,
/// view.page history pages and every other request do not).
fn acknowledges(method: &str, mirror: bool) -> bool { method == "view.open" && !mirror }

struct SubLogCacheEntry {
    store_path: std::path::PathBuf,
    thread: String,
    count: usize,
    value: Arc<Value>,
}
static SUB_LOG_CACHE: std::sync::Mutex<Vec<SubLogCacheEntry>> = std::sync::Mutex::new(Vec::new());
static SUB_LOG_HOST: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();

fn sub_log_cache_get(store_path: &std::path::Path, thread: &str, count: usize) -> Option<Arc<Value>> {
    let g = SUB_LOG_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    g.iter()
        .find(|e| e.count == count && e.thread == thread && e.store_path.as_path() == store_path)
        .map(|e| Arc::clone(&e.value))
}

fn sub_log_cache_put(store_path: std::path::PathBuf, thread: String, count: usize, value: Arc<Value>) {
    let mut g = SUB_LOG_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(e) = g.iter_mut().find(|e| e.thread == thread && e.store_path == store_path) {
        e.count = count;
        e.value = value;
        return;
    }
    if g.len() >= 64 {
        g.remove(0);
    }
    g.push(SubLogCacheEntry { store_path, thread, count, value });
}

/// Slice `s` into UTF-8 chunks of at most `max_chars` Unicode scalar values without allocating a `Vec<char>`.
fn split_str_by_chars(s: &str, max_chars: usize) -> Vec<&str> {
    if s.is_empty() || max_chars == 0 {
        return Vec::new();
    }
    let mut parts = Vec::with_capacity(s.len() / max_chars.max(1) + 1);
    let mut start = 0usize;
    let mut count = 0usize;
    for (idx, _) in s.char_indices() {
        if count == max_chars {
            parts.push(&s[start..idx]);
            start = idx;
            count = 0;
        }
        count += 1;
    }
    if start < s.len() {
        parts.push(&s[start..]);
    }
    parts
}

enum SubLogSnap {
    Ready(Arc<Value>),
    Hydrate { thread: String, count: usize, snap: crate::model::TailEntsSnap },
}

impl Hub {
    /// A view of the uberbot (or another bot, or its chat thread) whose home moved away: the same one on the machine that holds it now
    /// (`<link>~<id>`, net/homemove.rs), or back here; the reply names it as `nextTarget`, so a window that had Bub's chat open opens it there.
    async fn follow_home(&self, p: &Value) -> Option<Value> {
        let kind = p["target"]["kind"].as_str().unwrap_or("");
        let id = p["target"]["id"].as_str().unwrap_or("");
        if id.is_empty() || !matches!(kind, "bot" | "thread") { return None }
        // and back: a view of the far copy once the home came back here, when that machine no longer has it
        if crate::net::far::is(id) {
            let local = crate::net::far::local(id); let me = self.arc();
            let here = if kind == "bot" { (match crate::bots::api::of(&me) { Some(b) => b.world_read().await.bot(&local).map_or(false, |x| !x.deleted), None => false }) && !self.mirrors().has_bot(&crate::net::far::link(id), &local) }
                else { self.model().await.threads.get(&local).map_or(false, |t| !t.deleted && t.project.is_empty()) && !self.far().map_or(false, |f| f.has(id)) };
            return (here && self.setting_lean("home.at").await.unwrap_or_default().is_empty()).then(|| json!({"kind": kind, "id": local}))
        }
        let at = self.setting_lean("home.at").await.unwrap_or_default(); if at.is_empty() { return None }
        let link = serde_json::from_str::<Value>(&at).ok().and_then(|v| v["link"].as_str().map(str::to_string)).filter(|l| !l.is_empty())?;
        let moved = if kind == "bot" {
            let me = self.arc();
            let gone = match crate::bots::api::of(&me) { Some(b) => b.world_read().await.bot(id).map_or(true, |x| x.deleted), None => true };
            (gone && self.mirrors().has_bot(&link, id)).then(|| crate::net::far::id(&link, id))
        } else {
            let project = self.model().await.threads.get(id).map(|t| t.project.clone()); let far = self.far();
            crate::net::homemove::moved_thread(&at, id, project.as_deref(), &|x| far.as_ref().map_or(false, |f| f.has(x)))
        };
        moved.map(|to| json!({"kind": kind, "id": to}))
    }
    /// The view branch of `Hub::request`: `m` starts with "view.".
    pub(crate) async fn view_request(&self, c: &mut Conn, id: Value, m: &str, msg: &Value) -> Vec<Value> {
        let p = msg.get("p").unwrap_or(&Value::Null);
        let rid = id.as_u64().unwrap_or(0);
        let hubname = p.get("hub").and_then(Value::as_str).unwrap_or("");
        let valid = rid > CONTROL_ID_FLOOR && p.get("version") == Some(&json!(1))
            && p.get("generation").and_then(Value::as_str) == Some(c.gen.as_str()) && p.get("epoch").and_then(Value::as_str) == Some(self.epoch.as_str())
            && !hubname.is_empty() && within(hubname, 1024)
            && p.get("requestRevision").and_then(Value::as_u64).map(|n| n > 0 && n <= u32::MAX as u64).unwrap_or(false)
            && target_valid(p.get("target").unwrap_or(&Value::Null));
        if !valid { return vec![error(&id, "STALE_CONNECTION")] }
        match m {
            "view.open" | "view.update" | "view.action" | "view.page" => {}
            _ => return vec![error(&id, "INVALID_REQUEST")],
        }
        if m != "view.open" && p.get("viewId").and_then(Value::as_str) != Some(c.view_id.as_str()) { return vec![error(&id, "STALE_VIEW")] }
        let view_id = if m == "view.open" { format!("{}:{}", c.gen, rid) } else { c.view_id.clone() };
        // the desktop client's cid (one per app process, kept across reconnects): which window holds a KiCad pane (kicad/embed.rs)
        if m == "view.open" { if let Some(cid) = p.get("cid").and_then(Value::as_str) { crate::files::kicad::embed::note_client_cid(c.client, cid); } }
        let rev = self.revision().await;
        // the home moved: the window is told where the same bot or chat is now (its identity fields stay the request's), and opens it there
        if let Some(next) = self.follow_home(p).await {
            let pol = json!({"remoteReady": false, "nextTarget": next, "session": p.get("session").cloned().unwrap_or(Value::Null), "cmds": []});
            return vec![json!({"t":"reply","id":id,"ok":true,"result":self.assemble(p, &view_id, rev, pol)})]
        }
        let mut params = clone_view_params(p);   // window, page, reads, local and hub-owned fields are excluded before the hub's own go in
        if let Some(o) = params.as_object_mut() {
            o.insert("designDesktop".into(), json!(design_desktop(c.local_view_socket, &p["client"], c.client)));
            // what the presenter needs of the hub: the view's id, the hub's signal revision (SignalRevision: activity lines and assistant text do not move it;
            // the native sidebar's saved pages no longer follow it, only the view, the choices and each list's own rows, present/native_sidebar.rs), this run's key
            o.insert("revision".into(), json!(self.signal_seq())); o.insert("viewId".into(), json!(view_id)); o.insert("nativeKey".into(), json!(self.native_key)); o.insert("now".into(), json!(now_ms()));
            if p["nativeSidebar"] == json!(1) { o.insert("noOverlay".into(), json!(true)); }
        }
        // a thread's window: the page out of the Rust index, the fold/context logic in native
        // view.page: the cursor names the page (`before`, an ordinal); the reply is a view.open-shaped one
        // a bot target's owner is its chat thread, which the bots lane knows (U.Bots.chat.of).
        // Fetch both the chat thread and the bot page in a single `bots.world_read()` acquisition.
        let (bot, bot_page) = match (p["target"]["kind"].as_str(), p["target"]["id"].as_str()) {
            (Some("bot"), Some(id)) => {
                let tab = if p["action"] == "bot-tab" { p["value"].as_str().unwrap_or("").to_string() } else { actor::route_tab(p).unwrap_or_default() };
                let from = if p["action"] == "bot-memory" { p["value"].as_str() } else if p["action"] == "bot-tab" { None } else { p["session"]["memoryFrom"].as_str() }.and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
                let tab = if p["action"] == "bot-memory" { "memory".to_string() } else { tab };
                let me = self.arc();
                let (th, pg) = Box::pin(crate::bots::bot_view_from(&me, id, &tab, now_ms() / 1000, from)).await;
                (th.map(|t| (id.to_string(), t)), pg)
            }
            _ => (None, None),
        };
        actor::set_bot(c.client, bot.clone());
        if let (Some(_), Some(pg), Some(o)) = (&bot, bot_page, params.as_object_mut()) {
            o.insert("botPage".into(), pg);
        }
        if let (("room", id), Some(o)) = ((p["target"]["kind"].as_str().unwrap_or(""), p["target"]["id"].as_str().unwrap_or("")), params.as_object_mut()) {
            let me = self.arc(); if let Some(pg) = Box::pin(crate::bots::room_page(&me, id, now_ms() / 1000)).await { o.insert("roomPage".into(), pg); }
        }
        let before = actor::page(c.client, &view_id, m, p["action"].as_str().unwrap_or(""), &p["target"], if m == "view.page" { page_before(p) } else { 0 });
        // the conversation the target shows: a thread's own, a bot's chat thread (a bot view without its window stays on "Updating conversation...")
        // and a swarm's page the thread its viewer is drawn for (present::swarmform::viewer_thread): drawn under the page, the viewer beside it
        let shown: Option<String> = match p["target"]["kind"].as_str() { Some("thread") => p["target"]["id"].as_str().map(str::to_string), Some("bot") => bot.as_ref().map(|(_, t)| t.clone()),
            Some("room") => Some(crate::present::swarmform::viewer_thread(&params["roomPage"])).filter(|t| !t.is_empty()), _ => None };
        // infinite context (bots/recall/progress.rs): how far the shown thread's memory is written, for its context chip
        if let (Some(th), Some(o)) = (shown.as_deref(), params.as_object_mut()) { if let Some(m) = crate::bots::recall::progress::shown(&self.cfg.home, th) { o.insert("memory".into(), m); } }
        let (window, page_json_arc, sub_log_ready) = match { prof!("view.window_for"); self.window_for(p, before, shown.as_deref()).await } {
            Some(out) => (Some(out.window), Some((out.page_source, out.bb, out.fp_bb, out.rows_fp, out.page_size, out.fold_boundary)), out.sub_log_ready),
            None => (None, None, None),
        };
        // The Rust presenter only checks `window.is_object()` and `window.remaining`; line 336 inserts the full `window` into `result` after presentation.
        if let (Some(w), Some(o)) = (&window, params.as_object_mut()) {
            o.insert("window".into(), if self.presenter.wants_log() { (**w).clone() } else { json!({"remaining": w["remaining"]}) });
        }
        let has_page = page_json_arc.is_some();
        let cached_page_for_presenter: Option<crate::present::thread::CachedPageSource> = if let Some((page_source, bb, fp_bb, rows_fp, page_size, fold_boundary)) = page_json_arc {
            if self.presenter.wants_log() {
                params["page"] = (*page_source.load()).clone();
                None
            } else {
                // Pass a lightweight stub with precomputed `_fp`, `pageSize`, and `foldBoundary` in `params["page"]`
                // and bind `page_source` lazily via `CachedPageGuard` on the presenter thread: zero 32-row clone
                // AND zero `page_json` inflate/parse on `TimelineCache` hit, zero-copy borrow on miss.
                let th = shown.as_deref().unwrap_or("");
                let mut stub = Map::with_capacity(7);
                stub.insert("thread".into(), Value::String(th.to_string()));
                stub.insert("before".into(), json!(before));
                stub.insert("backendBefore".into(), json!(bb));
                stub.insert("_fp".into(), rows_fp.to_json());
                stub.insert("_fpBb".into(), json!(fp_bb));
                stub.insert("pageSize".into(), json!(page_size));
                if let Some(fb) = fold_boundary {
                    stub.insert("foldBoundary".into(), Value::String(fb));
                }
                params["page"] = Value::Object(stub);
                Some(page_source)
            }
        } else {
            None
        };
        // the person's messages the hub took and the thread's agent has not logged yet, on the newest page only (present/thread.rs)
        if let (Some(th), true, 0) = (shown.as_deref(), has_page, before) { let inc = self.incoming(th); if !inc.is_empty() { if let Some(o) = params.as_object_mut() {
            o.insert("incoming".into(), Value::Array(inc.into_iter().map(|(id, text, at)| json!({"id": id, "text": text, "at": at})).collect())); } } }
        // the thread's subagent log, for the Subagents panel's rows and their drill-down (present/panels.rs `subs_at`)
        let has_sub_log = sub_log_ready.is_some();
        if let (Some(_th), true) = (shown.as_deref(), has_page) {
            let log = match sub_log_ready {
                Some(SubLogSnap::Ready(v)) => (*v).clone(),
                Some(SubLogSnap::Hydrate { thread, count, snap }) => (*self.hydrate_sub_log(thread, count, snap).await).clone(),
                None => Value::Null,
            };
            if let Some(o) = params.as_object_mut() { o.insert("subLog".into(), log); }
        }
        // the subagent this window has open over the thread (its session's `sub`: the call that started it), its own timeline in place of the thread's
        if let (Some(th), true) = (shown.as_deref(), has_page) { if let Some(k) = p["session"]["sub"].as_str().filter(|k| !k.is_empty() && k.len() <= 256) {
            let v = if has_sub_log { self.sub_view_for(th, k).await } else { Value::Null };
            if let Some(o) = params.as_object_mut() { o.insert("subView".into(), v); } } }
        if let (Some(o), true) = (params.as_object_mut(), p.get("session").map_or(false, Value::is_object)) { o.insert("session".into(), actor::input(c.client, &view_id, p)); }
        { let reads = actor::take_reads(c.client, &view_id, &p["target"]); if let Some(o) = params.as_object_mut() { o.remove("reads"); if !reads.is_empty() { o.insert("reads".into(), Value::Array(reads)); } } }   // only the hub says what it read
        // Hub.autosettle.read_view: mark the opened thread read before building the view so the reply itself reflects the read state immediately.
        let mut rev = rev;
        if m == "view.open" {
            let th = match p["target"]["kind"].as_str() { Some("thread") => p["target"]["id"].as_str().map(str::to_string), Some("bot") => bot.as_ref().map(|(_, t)| t.clone()), _ => None };
            if let (Some(th_id), Some(pol)) = (th.as_deref().filter(|t| !t.is_empty()), crate::statehost::policies()) {
                if let Some(cwd) = pol.with_state(|st| composer::mention::thread_skill_facts(st, th_id).0).filter(|c| !c.is_empty()) {
                    crate::agents::skills::warm_popup_index(cwd);
                }
            }
            if let (Some(th), Some(pol)) = (th.filter(|t| !t.is_empty() && acknowledges(m, self.far().map_or(false, |f| f.has(t)))), crate::statehost::policies()) {
                let evs = pol.read(&th, now_ms() / 1000).await;
                if !evs.is_empty() && self.commit_many(&evs).await.is_ok() {
                    rev = self.revision().await;
                }
            }
        }
        actor::set_local(&mut params, actor::local_in(c.client, &view_id, m, &p["target"]));
        // the picture is built on the blocking pool: the Rust screens are synchronous (tens of ms of sidebar for a big home, and a wait on the policies'
        // lock while a commit holds it), and on a runtime worker they held up every other connection's reads and writes scheduled there
        let presented = { let pr = self.presenter.clone(); let rt = tokio::runtime::Handle::current();
            match tokio::task::spawn_blocking(prof_carry!(move || {
                let _page_guard = crate::present::thread::CachedPageGuard::set_source(cached_page_for_presenter);
                let mut originals = crate::retained::Originals::default();
                let res = originals.run(|| { prof!("present.view"); rt.block_on(pr.view_presented(&params)) });
                drop(_page_guard);
                // Drop `params` (which holds `session` + `subLog`) off the RPC critical path.
                #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
                let pending = crate::memory_bench::Pending::new();
                rt.spawn_blocking(move || {
                    drop(params);
                    #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
                    drop(pending);
                });
                res.map(|presented| (presented, originals))
            })).await { Ok(r) => r, Err(e) => Err(anyhow::anyhow!("presenter task: {e}")) } };
        let (presented, mut originals) = match presented {
            Ok(v) => v,
            Err(e) => {
                let err_kind = p["target"]["kind"].as_str().unwrap_or("?");
                let err_action = p["action"].as_str().unwrap_or("");
                let err_field = field_of(p);
                eprintln!("view unavailable: target {err_kind} action {err_action:?}{err_field}: {e:#}");
                return vec![unavailable(&id)];
            }
        }; // (content-free: kind, action and the presenter's reason)
        let (mut pol, presented_snap, snap_bots_in_body, presented_picker_agents, presented_thread_entries, presented_viewer_mech, presented_project_page) = (presented.value, presented.snap, presented.snap_bots_in_body, presented.picker_agents, presented.thread_entries, presented.viewer_mech, presented.project_page);
        // the policy's verdicts on the request: a refused native-sidebar-page action (Hub.thin.act.native) and a target that does not exist
        // (an unknown bot, room or project: STALE_VIEW), answered before anything is stored
        if let Some(code) = policy_error(&pol) { return vec![error(&id, code)] }
        let inv_id = if let Some(o) = pol.as_object_mut() {
            o.remove("refused"); o.remove("stale");
            o.remove("_snapId");
            o.remove("_invId").and_then(|v| v.as_u64()).unwrap_or(0)
        } else { 0 };
        actor::local_out(c.client, &view_id, &p["target"], &mut pol);
        actor::apply_in_place(c.client, &view_id, p, &mut pol);
        actor::mask_page_reply(p, &mut pol);
        if m == "view.open" { c.view_id = view_id.clone(); c.target = p["target"].clone(); }
        c.lastrev = rev;
        // a view.open keeps the bodies held: the next thread's picture is ops from the last one (the sidebar and chrome are the same), not the whole of it again
        let mut result = { prof!("view.assemble"); self.assemble(p, &view_id, rev, pol) };
        // the home (docs/PHONE-DATA.md, The home): where the uberbot lives, for the away row under Bub; a field of the picture, so the keyed delta carries it
        if let Some(o) = result.get_mut("shown").and_then(Value::as_object_mut) {
            Box::pin(self.enrich_shown(o, presented_snap.as_deref())).await;
        }
        let presented_window = if let (Some(w), Some(o)) = (window, result.as_object_mut()) {
            if o.contains_key("window") {
                o.insert("window".into(), Value::Null);
                Some(w)
            } else {
                None
            }
        } else {
            None
        };
        let result = originals.run(|| Self::delta_reply(c, p, result, presented_snap, snap_bots_in_body, inv_id, presented_picker_agents, presented_thread_entries, presented_viewer_mech, presented_project_page, presented_window));
        let mut answer_map = Map::with_capacity(4);
        answer_map.insert("t".into(), Value::String("reply".into()));
        answer_map.insert("id".into(), id.clone());
        answer_map.insert("ok".into(), Value::Bool(true));
        answer_map.insert("result".into(), result);
        let answer = Value::Object(answer_map);
        if p.get("viewControl") != Some(&json!(1)) { return vec![answer] } // as the JS hub: sent whole, the client refuses it
        // Measure serialized byte length without allocating a full JSON String unless segmentation is actually needed.
        let fits = {
            prof!("view.count_limit");
            struct CountLimit { n: usize, limit: usize }
            impl std::io::Write for CountLimit {
                fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                    self.n += buf.len();
                    if self.n > self.limit { Err(std::io::Error::new(std::io::ErrorKind::WriteZero, "over")) } else { Ok(buf.len()) }
                }
                fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
            }
            let mut cnt = CountLimit { n: 0, limit: REPLY_BYTES };
            serde_json::to_writer(&mut cnt, &answer).is_ok()
        };
        if fits { return vec![answer] }
        // segment: everything but `shown` travels as view.control parts, then the picture
        let mut rest = match answer {
            Value::Object(mut m) => match m.remove("result") {
                Some(Value::Object(r)) => r,
                _ => Map::new(),
            },
            _ => Map::new(),
        };
        let shown_val = rest.remove("shown");
        let control = serde_json::to_string(&Value::Object(rest)).unwrap_or_default();
        let parts = split_str_by_chars(&control, CONTROL_CHARS);
        let n = parts.len();
        let mut out: Vec<Value> = Vec::with_capacity(n + 1);
        for (i, part) in parts.into_iter().enumerate() {
            out.push(json!({"t":"view.control","id":id,"part":i,"last":i + 1 == n,"text":part}));
        }
        let mut picture = Map::with_capacity(2);
        if let Some(s) = shown_val { picture.insert("shown".into(), s); }
        picture.insert("controlId".into(), id.clone());
        let mut pic_reply = Map::with_capacity(4);
        pic_reply.insert("t".into(), Value::String("reply".into()));
        pic_reply.insert("id".into(), id);
        pic_reply.insert("ok".into(), Value::Bool(true));
        pic_reply.insert("result".into(), Value::Object(picture));
        out.push(Value::Object(pic_reply));
        out
    }

    pub(crate) async fn enrich_shown(&self, o: &mut Map<String, Value>, snap: Option<&crate::present::screen::SnapFields>) {
        prof!("view.enrich");
        struct EnrichPayload {
            home: Value,
            presence: Value,
            fleet: Value,
            second_machine_prompt: Option<Value>,
            conflicts: Option<(Value, String)>,
        }
        struct EnrichCached {
            hub_key: std::path::PathBuf,
            policy_rev: u64,
            store_fallback: usize,
            enrich_info_gen: u64,
            mirror_gen: u64,
            enrich_net_gen: u64,
            bot_name: Option<String>,
            at: std::time::Instant,
            payload: Arc<EnrichPayload>,
        }
        static ENRICH_CACHE: std::sync::LazyLock<std::sync::Mutex<Vec<EnrichCached>>> = std::sync::LazyLock::new(Default::default);
        const ENRICH_TTL: std::time::Duration = std::time::Duration::from_millis(300_000);

        let enrich_info_gen = self.enrich_info_gen();
        let mirror_gen = self.mirrors().enrich_generation();
        let enrich_net_gen = crate::net::enrich_state_gen();
        let policy = crate::statehost::policy_of(self);
        let policy_rev = policy.as_ref().map_or(0, |p| p.enrich_rev());
        let store_fallback = if policy_rev == 0 { self.store.len() } else { 0 };
        let bot_name_ref: Option<&str> = o.get("bots")
            .and_then(Value::as_array)
            .and_then(|bs| bs.first())
            .and_then(|b| b["name"].as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| snap.and_then(|s| s.first_bot_name.as_deref()));
        let hub_path = self.store.path();
        let hit_payload = {
            let cache = ENRICH_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            cache.iter().find(|c| {
                c.hub_key.as_path() == hub_path
                    && c.policy_rev == policy_rev
                    && c.store_fallback == store_fallback
                    && c.enrich_info_gen == enrich_info_gen
                    && c.mirror_gen == mirror_gen
                    && c.enrich_net_gen == enrich_net_gen
                    && c.bot_name.as_deref() == bot_name_ref
                    && c.at.elapsed() < ENRICH_TTL
            }).map(|c| Arc::clone(&c.payload))
        };
        if let Some(hit) = hit_payload {
            o.insert("home".into(), hit.home.clone());
            o.insert("presence".into(), hit.presence.clone());
            o.insert("fleet".into(), hit.fleet.clone());
            if let Some(sm) = &hit.second_machine_prompt {
                o.insert("secondMachinePrompt".into(), sm.clone());
            }
            if let Some((conflicts, uid)) = &hit.conflicts {
                o.insert("memoryConflicts".into(), conflicts.clone());
                o.insert("memoryConflictUid".into(), Value::String(uid.clone()));
            }
            return;
        }

        let me = self.arc();
        let info_arc = self.enrich_info_arc();
        let bot_name = bot_name_ref.map(str::to_string);
        let hub_key = hub_path.to_path_buf();

        let page_data = crate::net::start::peering().map(|p| crate::net::machinespage::with_presence(self, p.page_data()));
        let mirror_links: Vec<String> = if bot_name.is_some() {
            self.mirrors().names().into_iter().map(|(link, _)| link).collect()
        } else {
            Vec::new()
        };
        // Snapshot all `lean_keeps` settings needed by `home`, `machinespage`, `presence`, and `second_machine_prompt`
        // in a single `state.read` acquisition instead of 10-16 separate `setting_lean` calls.
        let snap_settings = policy.and_then(|p| {
            p.with_state(|st| {
                let get = |k: &str| st.settings.get(k).cloned().unwrap_or_default();
                let home_at = get("home.at");
                let boat = get(crate::net::alwayson::SETTING);
                let moving = get("home.moving");
                let uber_uid = get("uber.uid");
                let stays_on = st.settings.get(crate::net::alwayson::other::STAYS_ON).map(String::as_str) == Some("on");
                let picked = get(crate::net::alwayson::other::PICKED);
                let mut hidden = Vec::new();
                let mut tools = Vec::new();
                if let Some(linked) = page_data.as_ref().and_then(|pd| pd["linked"].as_array()).filter(|a| !a.is_empty()) {
                    let gate_active = st.settings.get(crate::present::fleet::prompts::BOT_TOOLS_GATE_KEY).map(String::as_str) == Some("1");
                    for l in linked {
                        let lid = l["id"].as_str().unwrap_or("");
                        if st.settings.get(&format!("machine.steps.hide.{lid}")).is_some_and(|v| !v.is_empty()) {
                            hidden.push(lid.to_string());
                        }
                        let allowed = match st.settings.get(&format!("bot.tools.{lid}")).map(String::as_str) {
                            Some("allow") => true,
                            Some("skip") => false,
                            _ => !gate_active,
                        };
                        if allowed {
                            tools.push(lid.to_string());
                        }
                    }
                }
                let mut bot_tools = std::collections::HashMap::with_capacity(mirror_links.len());
                for link in &mirror_links {
                    if let Some(v) = st.settings.get(&format!("bot.tools.{link}")) {
                        bot_tools.insert(link.clone(), v.clone());
                    }
                }
                (home_at, boat, moving, uber_uid, stays_on, picked, hidden, tools, bot_tools)
            })
        });
        let (home_val, presence_val, fleet_val, second_machine_prompt, conflicts_val, cacheable) = if let Some((home_at, boat, moving, uber_uid, stays_on, picked, hidden, tools, bot_tools)) = snap_settings {
            let home_facts = crate::net::home::read_with_settings(&me, &home_at, &boat, &moving).await;
            let here_name = home_facts.me_name.clone();
            let home_link = home_facts.at["link"].as_str().unwrap_or("").to_string();
            let is_moving = !home_facts.moving.is_null() || home_facts.queued > 0;
            let conflict_uid = if uber_uid.is_empty() { "uber".into() } else { uber_uid };
            let meta = crate::bots::view_bots_meta(&me, &conflict_uid, &home_facts.me_name).await;
            let home_val = crate::net::home::now_with_facts_and_settings(&home_facts, meta.has_local_uber, &meta.uber_named.1, info_arc.as_ref(), page_data.as_ref(), &home_at, stays_on, hidden, tools);
            let presence_val = crate::net::presence::now_with_settings(&me, home_facts, meta.uber_named, info_arc.as_ref(), page_data.as_ref(), stays_on, &picked);
            let fleet_val = crate::present::fleet::fleet_now_with(&me, &here_name, &home_link);
            let sm = bot_name.as_deref().and_then(|bn| crate::present::fleet::prompts::second_machine_prompt_with_settings(&me, bn, &here_name, &bot_tools)).map(|v| json!(v));
            let conflicts = (!meta.conflicts.is_empty()).then(|| (json!(meta.conflicts), conflict_uid));
            let pairing_active = page_data.as_ref().is_some_and(|pd| {
                pd["requests"].as_array().is_some_and(|a| !a.is_empty())
                    || pd["outgoing"].as_array().is_some_and(|a| !a.is_empty())
                    || pd["code"].is_object()
            });
            let draining = !home_link.is_empty() && crate::net::peerws::is_draining(&self.cfg.home, &home_link);
            let fleet_timed = matches!(fleet_val["label_key"].as_str(), Some("fleet.soak" | "fleet.probation"));
            (home_val, presence_val, fleet_val, sm, conflicts, !is_moving && !pairing_active && !draining && !fleet_timed)
        } else {
            let home_facts = crate::net::home::read(&me).await;
            let here_name = home_facts.me_name.clone();
            let home_link = home_facts.at["link"].as_str().unwrap_or("").to_string();
            let is_moving = !home_facts.moving.is_null() || home_facts.queued > 0;
            let conflict_uid = self.setting_lean("uber.uid").await.filter(|u| !u.is_empty()).unwrap_or_else(|| "uber".into());
            let meta = crate::bots::view_bots_meta(&me, &conflict_uid, &home_facts.me_name).await;
            let home_val = crate::net::home::now_with_facts(&me, &home_facts, meta.has_local_uber, &meta.uber_named.1, info_arc.as_ref(), page_data.as_ref()).await;
            let presence_val = crate::net::presence::now_with(&me, home_facts, meta.uber_named, info_arc.as_ref(), page_data.as_ref()).await;
            let fleet_val = crate::present::fleet::fleet_now_with(&me, &here_name, &home_link);
            let sm = match bot_name.as_deref() {
                Some(bn) => crate::present::fleet::prompts::second_machine_prompt_now(&me, bn, &here_name).await.map(|v| json!(v)),
                None => None,
            };
            let conflicts = (!meta.conflicts.is_empty()).then(|| (json!(meta.conflicts), conflict_uid));
            let pairing_active = page_data.as_ref().is_some_and(|pd| {
                pd["requests"].as_array().is_some_and(|a| !a.is_empty())
                    || pd["outgoing"].as_array().is_some_and(|a| !a.is_empty())
                    || pd["code"].is_object()
            });
            let draining = !home_link.is_empty() && crate::net::peerws::is_draining(&self.cfg.home, &home_link);
            let fleet_timed = matches!(fleet_val["label_key"].as_str(), Some("fleet.soak" | "fleet.probation"));
            (home_val, presence_val, fleet_val, sm, conflicts, !is_moving && !pairing_active && !draining && !fleet_timed)
        };
        if cacheable {
            let payload = Arc::new(EnrichPayload {
                home: home_val.clone(),
                presence: presence_val.clone(),
                fleet: fleet_val.clone(),
                second_machine_prompt: second_machine_prompt.clone(),
                conflicts: conflicts_val.clone(),
            });
            let mut cache = ENRICH_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            cache.retain(|c| !(c.hub_key == hub_key && c.bot_name == bot_name));
            if cache.len() >= 16 { cache.remove(0); }
            cache.push(EnrichCached {
                hub_key,
                policy_rev,
                store_fallback,
                enrich_info_gen,
                mirror_gen,
                enrich_net_gen,
                bot_name,
                at: std::time::Instant::now(),
                payload,
            });
        }
        o.insert("home".into(), home_val);
        o.insert("presence".into(), presence_val);
        o.insert("fleet".into(), fleet_val);
        if let Some(sm) = second_machine_prompt {
            o.insert("secondMachinePrompt".into(), sm);
        }
        if let Some((conflicts, uid)) = conflicts_val {
            o.insert("memoryConflicts".into(), conflicts);
            o.insert("memoryConflictUid".into(), json!(uid));
        }
    }

    /// The window object for a thread target (newest page); None for other targets or without program.
    /// `thread` is the conversation the target shows (V.Target.thread): a thread's own id, a bot's chat thread; none for the other targets.
    /// A thread's subagent log (`@sub:<thread>`, its newest SUB_WINDOW entries) as present/panels.rs's `sub_log`, with this machine's name: `{host, calls}`, null when
    /// the thread has none (a thread of another machine has none here). Read again only when the log grew, so a picture of a busy thread does not re-read it.
    pub(crate) async fn sub_log_for(&self, thread: &str) -> Value {
        let key = crate::agents::bg::log(thread);
        let (n, cached, tail_snap) = {
            let m = self.model().await;
            let n = m.count(&key);
            if n == 0 { return Value::Null }
            match sub_log_cache_get(self.store.path(), thread, n) {
                Some(v) => (n, Some(v), None),
                None => (n, None, Some(m.tail_ents_snap(&key, crate::present::panels::SUB_WINDOW))),
            }
        };
        match cached {
            Some(v) => (*v).clone(),
            None => match tail_snap {
                Some(snap) => (*self.hydrate_sub_log(thread.to_string(), n, snap).await).clone(),
                None => Value::Null,
            },
        }
    }

    async fn hydrate_sub_log(&self, thread: String, n: usize, snap: crate::model::TailEntsSnap) -> Arc<Value> {
        let store = self.store.clone();
        let v = tokio::task::spawn_blocking(prof_carry!(move || {
            let ents = snap.resolve();
            let rows: Vec<(String, String, String, u64)> = crate::model::Model::hydrate_tail(&store, &ents).into_iter().map(|r| (r.role, r.akind, r.text, r.at)).collect();
            crate::present::panels::sub_log(&rows)
        })).await.unwrap_or(Value::Null);
        let host = SUB_LOG_HOST.get_or_init(|| async { crate::net::botnet::name().await }).await;
        let full = Arc::new(json!({"host": host, "calls": v}));
        sub_log_cache_put(self.store.path().to_path_buf(), thread, n, Arc::clone(&full));
        full
    }

    /// One subagent's view (present/panels.rs `sub_view`): its head and its steps out of the thread's subagent log; null when the log has none of `key`.
    pub(crate) async fn sub_view_for(&self, thread: &str, key: &str) -> Value {
        if key.is_empty() { return Value::Null }
        let log = self.sub_log_for(thread).await; if log.is_null() { return Value::Null }
        let rows: Vec<(String, String, String, String, u64)> = self.tail(&crate::agents::bg::log(thread), crate::present::panels::VIEW_WINDOW)
            .await.into_iter().filter(|r| r.role == key).map(|r| (r.id, r.role, r.akind, r.text, r.at)).collect();
        let now = crate::agents::now_s();
        let view = |st: &crate::state::State| crate::present::panels::sub_view(st, thread, key, &rows, &log, now);
        crate::statehost::policies().and_then(|p| p.with_state(view)).unwrap_or_else(|| view(&Default::default())) // (no policy yet: its log alone)
    }

    /// Whether the newest input older than `page` started a backend turn (`thread::input_backend`): a page that begins inside such a turn hides its replies too.
    pub(crate) async fn backend_before(&self, far: Option<&std::sync::Arc<dyn crate::api::FarView>>, thread: &str, page: &crate::model::Page) -> bool {
        let Some(oldest) = page.rows.iter().map(|r| r.ord).min() else { return false };
        let older = match far {
            Some(f) => f.page(thread, oldest, 32).map(|p| p.rows),
            None => self.page(thread, oldest, 32).await.ok().map(|p| p.rows),
        };
        let mut rows = older.unwrap_or_default();
        rows.retain(|r| r.thread == thread);
        rows.sort_by(|a, b| b.seq.cmp(&a.seq));
        crate::present::thread::last_input_backend(&rows)
    }
    async fn window_for(&self, p: &Value, before: u64, thread: Option<&str>) -> Option<WindowForOut> {
        let t = p.get("target")?;
        let thread = thread?;
        // a thread of a linked machine: its page and context come from the mirror (net/farstore.rs), not from this hub's model
        let far = self.far().filter(|f| f.has(thread));
        let bot = if far.is_some() { crate::data::far_bot(self, thread) } else { crate::data::bot_chat(thread) }; // (a bot of a linked machine: its mirror's state says)
        if let Some(f) = &far {
            let page = f.page(thread, before, 32)?;
            let bb = if bot { self.backend_before(Some(f), thread, &page).await } else { false };
            let mut req = Map::with_capacity(3);
            req.insert("target".into(), t.clone());
            req.insert("backendBefore".into(), json!(bb));
            if let Some(a) = p.get("anchor") { req.insert("anchor".into(), a.clone()); }
            let req = Value::Object(req);
            let ctx = if before == 0 { vec![] } else { f.latest_context(thread) };
            let w = if let Some(w) = crate::present::window::window_in(&page, &ctx, &self.epoch, before, &req, bot) {
                w
            } else {
                if !self.presenter.wants_log() { return None }
                let bin = self.window_bin.get()?;
                crate::window::compute(bin, &std::env::temp_dir(), thread, &self.epoch, before, &page, &ctx, &req).await?
            };
            let mut pj = page_json(thread, before, page);
            pj["backendBefore"] = json!(bb);
            let fp_bb = bot && bb;
            let rows_len = pj["rows"].as_array().map_or(0, Vec::len);
            let page_size = pj["pageSize"].as_u64().unwrap_or(32).min(rows_len as u64) as usize;
            let fold_boundary = pj["foldBoundary"].as_str().map(str::to_string);
            let rows_fp = crate::present::thread::fingerprint_rows(pj["rows"].as_array().map(Vec::as_slice).unwrap_or(&[]), fp_bb);
            return Some(WindowForOut {
                window: Arc::new(w),
                page_source: crate::present::thread::CachedPageSource::from_arc(Arc::new(pj)),
                bb,
                fp_bb,
                rows_fp,
                page_size,
                fold_boundary,
                sub_log_ready: None,
            });
        }
        let sub_key = crate::agents::bg::log(thread);
        let anchor_id = p.get("anchor").and_then(|a| a.get("id")).and_then(Value::as_str).unwrap_or("");
        let anchor_offset = p.get("anchor").and_then(|a| a.get("offset")).and_then(Value::as_u64);
        let target_kind = t.get("kind").and_then(Value::as_str).unwrap_or("");
        let target_id = t.get("id").and_then(Value::as_str).unwrap_or("");
        let (cached_hit, cache_key_opt, ents_snap_opt, sub_raw) = {
            let m = self.model().await;
            if !m.threads.contains_key(thread) { return None }
            let stamp = m.thread_page_stamp(thread);
            let wkey_ref = WindowPageKeyRef {
                store_path: self.store.path(),
                thread,
                before,
                bot,
                epoch: &self.epoch,
                target_kind,
                target_id,
                anchor_id,
                anchor_offset,
                stamp,
            };
            let hit = window_page_cache_get(&wkey_ref);
            let sub_n = m.count(&sub_key);
            let sub_raw = if sub_n == 0 {
                None
            } else if let Some(cached) = sub_log_cache_get(self.store.path(), thread, sub_n) {
                Some(Err(cached))
            } else {
                Some(Ok((thread.to_string(), sub_n, m.tail_ents_snap(&sub_key, crate::present::panels::SUB_WINDOW))))
            };
            if hit.is_some() {
                (hit, None, None, sub_raw)
            } else {
                let ctx_plan = if before == 0 {
                    LatestCtxPlan::None
                } else {
                    let ckey_ref = LatestContextKeyRef {
                        store_path: self.store.path(),
                        thread,
                        stamp,
                        bot,
                    };
                    if let Some(cached) = latest_context_cache_get(&ckey_ref) {
                        LatestCtxPlan::Cached(cached)
                    } else {
                        let recent_u = m.recent_user_seqs(thread);
                        let recent_a = m.recent_assistant_seqs(thread);
                        let tail = (recent_u.is_empty() || recent_a.is_empty()).then(|| m.context_snap(thread, 128));
                        LatestCtxPlan::Resolve(Box::new(LatestCtxResolve {
                            key: ckey_ref.to_owned(),
                            recent_u,
                            recent_a,
                            tail,
                        }))
                    }
                };
                (None, Some(wkey_ref.to_owned()), Some((m.display_snap(thread, before), ctx_plan)), sub_raw)
            }
        };
        let sub_snap = match sub_raw {
            Some(Err(cached)) => Some(SubLogSnap::Ready(cached)),
            Some(Ok((thread, count, snap))) => Some(SubLogSnap::Hydrate { thread, count, snap }),
            None => None,
        };
        if let Some(hit) = cached_hit {
            let window = match hit.window.try_load_hot() {
                Some(w) => w,
                None => {
                    let h = Arc::clone(&hit);
                    tokio::task::spawn_blocking(move || h.window.load()).await.ok()?
                }
            };
            let hot_page = hit.page_json.try_load_hot();
            promote_window(&hit, &window, hot_page.as_ref(), true);
            let page_source = match hot_page {
                Some(pj) => crate::present::thread::CachedPageSource::from_arc(pj),
                None => {
                    let h = Arc::clone(&hit);
                    crate::present::thread::CachedPageSource::lazy(hit.key.thread.clone(), move || {
                        let pj = h.page_json.load();
                        promote_window_page(&h, &pj);
                        pj
                    })
                }
            };
            return Some(WindowForOut {
                window,
                page_source,
                bb: hit.bb,
                fp_bb: hit.fp_bb,
                rows_fp: hit.rows_fp,
                page_size: hit.page_size,
                fold_boundary: hit.fold_boundary.clone(),
                sub_log_ready: sub_snap,
            });
        }
        let (ents_snap, ctx_plan) = ents_snap_opt?;
        // Resolve disk slices + hydrate page/context + compute window off the tokio async worker thread.
        let store = self.store.clone();
        let thread_owned = thread.to_string();
        let epoch_owned = self.epoch.clone();
        let mut req_map = Map::with_capacity(3);
        req_map.insert("target".into(), t.clone());
        if let Some(a) = p.get("anchor") { req_map.insert("anchor".into(), a.clone()); }
        let blocking = tokio::task::spawn_blocking(prof_carry!(move || {
            let (resolved, picks) = ents_snap.pick(32);
            let older_p = if bot {
                picks.picks.iter().min_by_key(|e| e.ord).copied().map(|oldest| resolved.page_picks_before_ent(oldest, 32))
            } else {
                None
            };
            let page = crate::model::Model::hydrate_page(&store, picks).ok()?;
            let bb = if bot {
                match older_p {
                    Some(op) => {
                        let mut rows = crate::model::Model::hydrate_page(&store, op).ok().map(|p| p.rows).unwrap_or_default();
                        rows.retain(|r| r.thread == thread_owned);
                        rows.sort_by(|a, b| b.seq.cmp(&a.seq));
                        crate::present::thread::last_input_backend(&rows)
                    }
                    None => false,
                }
            } else {
                false
            };
            req_map.insert("backendBefore".into(), json!(bb));
            let req = Value::Object(req_map);
            let ctx: Arc<Vec<crate::model::Row>> = match ctx_plan {
                LatestCtxPlan::None => Arc::new(Vec::new()),
                LatestCtxPlan::Cached(cached) => cached,
                LatestCtxPlan::Resolve(resolve) => {
                    let LatestCtxResolve { key, recent_u, recent_a, tail } = *resolve;
                    let (mut found_u, mut found_a) = hydrate_latest_from_recent(&store, &recent_u, &recent_a, bot);
                    if found_u.is_some() && found_a.is_some() {
                        let ctx_arc = Arc::new(pack_latest_context(found_u, found_a));
                        latest_context_cache_put(key, Arc::clone(&ctx_arc));
                        ctx_arc
                    } else if let Some(snap) = tail {
                        let ctx_e = snap.resolve().latest_context_ents(128);
                        let checked = ctx_e.len();
                        scan_latest_context_missing(&store, &ctx_e, bot, &mut found_u, &mut found_a, 16);
                        if (found_u.is_some() && found_a.is_some()) || checked < 128 {
                            let ctx_arc = Arc::new(pack_latest_context(found_u, found_a));
                            latest_context_cache_put(key, Arc::clone(&ctx_arc));
                            ctx_arc
                        } else {
                            return Some(Err((page, bb, req, FallbackCtx::NeedFull(Box::new(FallbackNeedFull { stamp: key.stamp, found_u, found_a, already_checked: checked })))));
                        }
                    } else {
                        return Some(Err((page, bb, req, FallbackCtx::NeedFull(Box::new(FallbackNeedFull { stamp: key.stamp, found_u, found_a, already_checked: 0 })))));
                    }
                }
            };
            let w = crate::present::window::window_in(&page, &ctx, &epoch_owned, before, &req, bot);
            if let Some(w) = w {
                let mut pj = page_json(&thread_owned, before, page);
                pj["backendBefore"] = json!(bb);
                let fp_bb = bot && bb;
                let rows = pj["rows"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                crate::files::share::warm_linkable_page_rows(rows);
                let rows_fp = crate::present::thread::fingerprint_rows(rows, fp_bb);
                Some(Ok((w, pj, bb, fp_bb, rows_fp)))
            } else {
                Some(Err((page, bb, req, FallbackCtx::Ready(ctx))))
            }
        }))
        .await
        .ok()??;
        let (w, pj, bb, fp_bb, rows_fp) = match blocking {
            Ok(done) => done,
            Err((page, bb, req, fallback_ctx)) => {
                let ctx: Arc<Vec<crate::model::Row>> = match fallback_ctx {
                    FallbackCtx::Ready(c) => c,
                    FallbackCtx::NeedFull(nf) => {
                        let FallbackNeedFull { stamp: prev_stamp, mut found_u, mut found_a, mut already_checked } = *nf;
                        let (stamp2, snap) = {
                            let m = self.model().await;
                            (m.thread_page_stamp(thread), m.thread_ents_snap(thread, 0))
                        };
                        if stamp2 != prev_stamp {
                            found_u = None;
                            found_a = None;
                            already_checked = 0;
                        }
                        let store = self.store.clone();
                        let key = LatestContextKey {
                            store_path: self.store.path().to_path_buf(),
                            thread: thread.to_string(),
                            stamp: stamp2,
                            bot,
                        };
                        tokio::task::spawn_blocking(prof_carry!(move || {
                            let all_ents = snap.resolve().latest_context_ents(usize::MAX);
                            let skip = already_checked.min(all_ents.len());
                            let init_chunk = if skip > 0 { 256 } else { 16 };
                            scan_latest_context_missing(&store, &all_ents[skip..], bot, &mut found_u, &mut found_a, init_chunk);
                            let ctx_arc = Arc::new(pack_latest_context(found_u, found_a));
                            latest_context_cache_put(key, Arc::clone(&ctx_arc));
                            ctx_arc
                        }))
                        .await
                        .unwrap_or_else(|_| Arc::new(Vec::new()))
                    }
                };
                let w = if let Some(w) = crate::present::window::window_in(&page, &ctx, &self.epoch, before, &req, bot) {
                    w
                } else {
                    // what Rust does not answer (None) is the helper's, and only while the policy helper runs: the window helper is a child process the policy's V needs. A hub without the helper
                    // starts nothing for any target, whatever BACKPLANE_WINDOW_BIN says (wants_log is false while the helper is not running): the native refusal stands
                    if !self.presenter.wants_log() { return None }
                    let bin = self.window_bin.get()?;
                    crate::window::compute(bin, &std::env::temp_dir(), thread, &self.epoch, before, &page, &ctx, &req).await?
                };
                let mut pj = page_json(thread, before, page);
                pj["backendBefore"] = json!(bb);
                let fp_bb = bot && bb;
                let rows_fp = crate::present::thread::fingerprint_rows(pj["rows"].as_array().map(Vec::as_slice).unwrap_or(&[]), fp_bb);
                (w, pj, bb, fp_bb, rows_fp)
            }
        };
        let rows_len = pj["rows"].as_array().map_or(0, Vec::len);
        let page_size = pj["pageSize"].as_u64().unwrap_or(32).min(rows_len as u64) as usize;
        let fold_boundary = pj["foldBoundary"].as_str().map(str::to_string);
        let window_arc = Arc::new(w);
        let pj_arc = Arc::new(pj);
        if let Some(wkey) = cache_key_opt {
            let w_expanded = crate::json_budget::weight(&window_arc);
            let pj_expanded = crate::json_budget::weight(&pj_arc);
            let (window, page_json) = WindowValue::pair(&window_arc, w_expanded, &pj_arc, pj_expanded);
            let cached = Arc::new(CachedWindowPage {
                key: wkey,
                window_expanded_bytes: w_expanded,
                expanded_bytes: w_expanded + pj_expanded,
                bytes: window.packed.bytes() + page_json.packed.bytes(),
                window,
                page_json,
                bb,
                fp_bb,
                rows_fp,
                page_size,
                fold_boundary: fold_boundary.clone(),
            });
            promote_window(&cached, &window_arc, Some(&pj_arc), false);
            window_page_cache_put(cached);
        }
        Some(WindowForOut {
            window: window_arc,
            page_source: crate::present::thread::CachedPageSource::from_arc(pj_arc),
            bb,
            fp_bb,
            rows_fp,
            page_size,
            fold_boundary,
            sub_log_ready: sub_snap,
        })
    }

    /// Vd.output: a client that offered {viewDelta:{version:1, token}} holds the body sent under that token; it gets
    /// the ops from it ({"viewDelta":{version, base, token, ops}}) in place of the body's fields, else the whole body
    /// with a token to name it. Up to sixteen complete bodies are kept.
    fn delta_reply(
        c: &mut Conn,
        p: &Value,
        mut result: Value,
        snap: Option<std::sync::Arc<crate::present::screen::SnapFields>>,
        snap_bots_in_body: bool,
        inv_id: u64,
        picker_agents: Option<(u64, std::sync::Arc<Value>)>,
        thread_entries: Option<crate::presenter::DeferredEntries>,
        viewer_mech: Option<crate::presenter::DeferredViewerMech>,
        project_page: Option<(u64, std::sync::Arc<Value>)>,
        window: Option<std::sync::Arc<Value>>,
    ) -> Value {
        prof!("view.delta");
        let offered = p["viewDelta"]["version"] == json!(1);
        let rev = p["requestRevision"].as_u64().unwrap_or(0);
        if !(offered && result["remoteReady"] == json!(true) && result.get("shown").is_some() && result.get("nextTarget").is_none() && rev > 0) {
            if let (Some(w), Some(o)) = (window.as_deref(), result.as_object_mut()) {
                if o.contains_key("window") {
                    o.insert("window".into(), w.clone());
                }
            }
            if let Some(sm) = result.get_mut("shown").and_then(Value::as_object_mut) {
                if let Some(sf) = snap.as_deref() {
                    crate::present::screen::hydrate_shown_in_place(sm, sf, snap_bots_in_body);
                }
                if let Some((_, pa)) = picker_agents.as_ref() {
                    crate::present::screen::hydrate_picker_agents_in_place(sm, pa.as_ref());
                }
                if let Some(te) = thread_entries.as_ref() {
                    crate::present::screen::hydrate_thread_entries_in_place(sm, te);
                }
                if let Some(vm) = viewer_mech.as_ref() {
                    crate::present::screen::hydrate_viewer_mech_in_place(sm, vm);
                }
                if let Some((_, pp)) = project_page.as_ref() {
                    crate::present::screen::hydrate_project_page_in_place(sm, pp.as_ref());
                }
            }
            return result;
        }
        let token = rev.to_string();
        let base = p["viewDelta"]["token"].as_str().unwrap_or("");
        let mut body = Map::with_capacity(4);
        if let Some(obj) = result.as_object_mut() {
            for k in ["shown", "session", "window", "overlay"] {
                if let Some(v) = obj.remove(k) { body.insert(k.into(), v); }
            }
        }
        let body = Value::Object(body);
        let draft = p["session"]["drafts"][p["session"]["sel"].as_str().unwrap_or("")].as_str().unwrap_or("");
        let mut decoded = None;
        let old = c.sent.iter().find(|s| s.token == base).and_then(|item| match &item.picture {
            Picture::Current(pic) | Picture::Shell(pic, _) => Some(pic.as_ref()),
            Picture::Previous(bytes) => {
                decoded = SentPicture::thaw(bytes);
                decoded.as_ref()
            }
        });
        let mut meta = Map::with_capacity(4); meta.insert("version".into(), json!(1));
        let out = match old.and_then(|old_s| {
            let ctx = crate::delta::SnapDiffCtx {
                old_snap: old_s.snap.as_deref(),
                new_snap: snap.as_deref(),
                old_bots_in_body: old_s.snap_bots_in_body,
                new_bots_in_body: snap_bots_in_body,
                skip_inv: old_s.inv_id != 0 && old_s.inv_id == inv_id,
                old_picker_agents: old_s.picker_agents.as_ref().map(|(id, v)| (*id, v.as_ref())),
                new_picker_agents: picker_agents.as_ref().map(|(id, v)| (*id, v.as_ref())),
                old_thread_entries: old_s.thread_entries.as_ref(),
                new_thread_entries: thread_entries.as_ref(),
                old_viewer_mech: old_s.viewer_mech.as_ref(),
                new_viewer_mech: viewer_mech.as_ref(),
                old_project_page: old_s.project_page.as_ref().map(|(id, v)| (*id, v.as_ref())),
                new_project_page: project_page.as_ref().map(|(id, v)| (*id, v.as_ref())),
                old_window: old_s.window.as_deref(),
                new_window: window.as_deref(),
            };
            crate::delta::diff_with_snaps(&old_s.body, &body, &ctx)
        }) {
            Some(ops) => {
                meta.insert("base".into(), json!(base)); meta.insert("token".into(), json!(token)); meta.insert("ops".into(), crate::delta::ops_into_json(ops, draft));
                if let Some(o) = result.as_object_mut() { o.insert("viewDelta".into(), Value::Object(meta)); }
                result
            }
            None if crate::delta::draft_is_long(draft) => {
                let hydrated;
                let whole_src = if snap.is_some() || picker_agents.is_some() || thread_entries.is_some() || viewer_mech.is_some() || project_page.is_some() || window.is_some() {
                    let mut b = body.clone();
                    if let (Some(w), Some(bo)) = (window.as_deref(), b.as_object_mut()) {
                        if bo.contains_key("window") {
                            bo.insert("window".into(), w.clone());
                        }
                    }
                    if let Some(sm) = b.get_mut("shown").and_then(Value::as_object_mut) {
                        if let Some(sf) = snap.as_deref() {
                            crate::present::screen::hydrate_shown_in_place(sm, sf, snap_bots_in_body);
                        }
                        if let Some((_, pa)) = picker_agents.as_ref() {
                            crate::present::screen::hydrate_picker_agents_in_place(sm, pa.as_ref());
                        }
                        if let Some(te) = thread_entries.as_ref() {
                            crate::present::screen::hydrate_thread_entries_in_place(sm, te);
                        }
                        if let Some(vm) = viewer_mech.as_ref() {
                            crate::present::screen::hydrate_viewer_mech_in_place(sm, vm);
                        }
                        if let Some((_, pp)) = project_page.as_ref() {
                            crate::present::screen::hydrate_project_page_in_place(sm, pp.as_ref());
                        }
                    }
                    hydrated = b;
                    &hydrated
                } else {
                    &body
                };
                meta.insert("base".into(), json!("")); meta.insert("token".into(), json!(token)); meta.insert("ops".into(), crate::delta::whole_ops(whole_src, draft));
                if let Some(o) = result.as_object_mut() { o.insert("viewDelta".into(), Value::Object(meta)); }
                result
            }
            None => {
                if let (Some(o), Some(bo)) = (result.as_object_mut(), body.as_object()) {
                    for (k, v) in bo { o.insert(k.clone(), v.clone()); }
                    if let Some(w) = window.as_deref() {
                        if o.contains_key("window") {
                            o.insert("window".into(), w.clone());
                        }
                    }
                    if let Some(sm) = o.get_mut("shown").and_then(Value::as_object_mut) {
                        if let Some(sf) = snap.as_deref() {
                            crate::present::screen::hydrate_shown_in_place(sm, sf, snap_bots_in_body);
                        }
                        if let Some((_, pa)) = picker_agents.as_ref() {
                            crate::present::screen::hydrate_picker_agents_in_place(sm, pa.as_ref());
                        }
                        if let Some(te) = thread_entries.as_ref() {
                            crate::present::screen::hydrate_thread_entries_in_place(sm, te);
                        }
                        if let Some(vm) = viewer_mech.as_ref() {
                            crate::present::screen::hydrate_viewer_mech_in_place(sm, vm);
                        }
                        if let Some((_, pp)) = project_page.as_ref() {
                            crate::present::screen::hydrate_project_page_in_place(sm, pp.as_ref());
                        }
                    }
                    meta.insert("base".into(), json!("")); meta.insert("token".into(), json!(token));
                    o.insert("viewDelta".into(), Value::Object(meta));
                }
                result
            }
        };
        keep_sent(&mut c.sent, SentBody { token, picture: Picture::Current(Box::new(SentPicture {
            body, snap, snap_bots_in_body, inv_id, picker_agents, thread_entries, viewer_mech, project_page, window
        })) }, base);
        out
    }

    /// Hub.thin.result: identity fields in front, in the order the JS hub gives them.
    fn assemble(&self, p: &Value, view_id: &str, rev: u64, mut pol: Value) -> Value {
        let mut o = Map::with_capacity(16);
        let remote_ready = pol.get("remoteReady").and_then(Value::as_bool).unwrap_or(false);
        o.insert("remoteReady".into(), json!(remote_ready));
        o.insert("viewRevision".into(), json!(rev.to_string()));
        o.insert("renderer".into(), json!("mobile"));
        o.insert("viewId".into(), json!(view_id));
        o.insert("target".into(), p["target"].clone());
        o.insert("requestRevision".into(), p["requestRevision"].clone());
        o.insert("epoch".into(), p["epoch"].clone());
        o.insert("generation".into(), p["generation"].clone());
        o.insert("hub".into(), p["hub"].clone());
        o.insert("version".into(), json!(1));
        o.insert("mailDraftContext".into(), Value::Null);
        let mut po = pol.as_object_mut();
        if !remote_ready && po.as_ref().and_then(|m| m.get("remoteReady")) == Some(&json!(false)) {
            if let Some(n) = po.as_mut().and_then(|m| m.remove("nextTarget")) { o.insert("nextTarget".into(), n); }
            o.insert("session".into(), po.as_mut().and_then(|m| m.remove("session")).unwrap_or(Value::Null));
            o.insert("cmds".into(), po.as_mut().and_then(|m| m.remove("cmds")).unwrap_or(json!([])));
        } else {
            o.insert("window".into(), empty_window());
            o.insert("cmds".into(), po.as_mut().and_then(|m| m.remove("cmds")).unwrap_or(json!([])));
            o.insert("session".into(), po.as_mut().and_then(|m| m.remove("session")).unwrap_or(Value::Null));
            let shown = po.as_mut().and_then(|m| m.remove("shown")).unwrap_or(Value::Null);
            o.insert("shown".into(), crate::wire::shown_with_side_by_side(shown));
            if let Some(ov) = po.as_mut().and_then(|m| m.remove("overlay")) { o.insert("overlay".into(), ov); }
        }
        Value::Object(o)
    }
}

#[cfg(test)]
mod nohelper_tests {
    use super::*;
    // the person's rule: a hub with no helper starts no process for a thread view, BACKPLANE_WINDOW_BIN or not
    #[tokio::test] async fn without_the_helper_window_for_starts_nothing() {
        let home = crate::plat::tmp::dir("nohelper");
        std::fs::write(home.join("events.jsonl"), "{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"x\",\"root\":\"/tmp\",\"at\":1}\n{\"$\":\"ThreadCreated\",\"id\":\"t1\",\"project\":\"p1\",\"title\":\"T\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1}\n").unwrap();
        let spy = home.join("spy-ran"); let script = home.join("window-spy.sh");
        std::fs::write(&script, format!("#!/bin/sh\ntouch {}\n", crate::plat::fs::script_path(&spy))).unwrap();
        { use crate::plat::fs::PermissionsExt; std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap(); }
        let cfg = crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let h = Hub::start(cfg, std::sync::Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let _ = h.window_bin.set(script);
        let out = h.window_for(&json!({"target": {"kind": "thread", "id": "t1"}}), 0, Some("t1")).await;
        // the Rust window may answer (that is the point: a thread view without the helper); what matters is that nothing was started for it
        let _ = out;
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(!spy.exists(), "the window helper must never have been started");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[tokio::test] async fn window_for_32row_bench() {
        let home = crate::plat::tmp::dir("winbench");
        let mut lines = String::new();
        lines.push_str("{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"Bench\",\"root\":\"/tmp\",\"at\":1}\n");
        lines.push_str("{\"$\":\"ThreadCreated\",\"id\":\"t1\",\"project\":\"p1\",\"title\":\"T\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1}\n");
        let chunk = "Analysis of power rail impedance, decoupling network, and trace geometry across layers 1-4. ".repeat(20);
        for i in 0..64u64 {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            let ev = json!({"$":"MessagePosted","thread":"t1","msg":format!("m{i}"),"role":role,"text":format!("Message {i}: {chunk}"),"at":100 + i});
            lines.push_str(&ev.to_string());
            lines.push('\n');
        }
        std::fs::write(home.join("events.jsonl"), lines).unwrap();
        let cfg = crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let h = Hub::start(cfg, std::sync::Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let req = json!({"target": {"kind": "thread", "id": "t1"}});
        // Warmup
        let _ = h.window_for(&req, 0, Some("t1")).await.unwrap();
        let iters = 200usize;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let out = h.window_for(&req, 0, Some("t1")).await.unwrap();
            std::hint::black_box((out.window, out.page_source.try_loaded(), out.rows_fp));
        }
        let ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        eprintln!("WINDOW_FOR_32ROW_BENCH: {ms:.3}ms/call ({iters} iters)");
        let _ = std::fs::remove_dir_all(&home);
    }

    // These tests clear the same process-wide caches. A concurrent reset between
    // warming a page and checking its next hit invalidates the measurement.
    static WINDOW_CACHE_TEST: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[tokio::test] async fn window_page_cache_hits_and_invalidates_on_new_message_and_anchor() {
        let _cache_guard = WINDOW_CACHE_TEST.lock().await;
        clear_window_page_cache_for_test();
        let home = crate::plat::tmp::dir("wincache");
        std::fs::write(
            home.join("events.jsonl"),
            "{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"P\",\"root\":\"/tmp\",\"at\":1}\n\
             {\"$\":\"ThreadCreated\",\"id\":\"t1\",\"project\":\"p1\",\"title\":\"T\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1}\n\
             {\"$\":\"MessagePosted\",\"thread\":\"t1\",\"msg\":\"m1\",\"role\":\"user\",\"text\":\"hello\",\"at\":10}\n",
        ).unwrap();
        let cfg = crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let h = Hub::start(cfg, std::sync::Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let req = json!({"target": {"kind": "thread", "id": "t1"}});
        let first = h.window_for(&req, 0, Some("t1")).await.unwrap();
        let second = h.window_for(&req, 0, Some("t1")).await.unwrap();
        let first_pj = first.page_source.load();
        let second_pj = second.page_source.load();
        assert!(Arc::ptr_eq(&first.window, &second.window), "unchanged thread must hit WINDOW_PAGE_CACHE for window");
        assert!(Arc::ptr_eq(&first_pj, &second_pj), "unchanged thread must hit WINDOW_PAGE_CACHE for page_json");
        assert_eq!(first.rows_fp, second.rows_fp);
        let observed = Arc::downgrade(&first_pj);
        drop((first, second, first_pj, second_pj));
        let first = h.window_for(&req, 0, Some("t1")).await.unwrap();
        let first_pj = first.page_source.load();
        assert!(observed.ptr_eq(&Arc::downgrade(&first_pj)), "hot page should survive between requests");

        // After release_hot_windows() (and once the background async packer releases its Arc),
        // a cache hit must keep page_source lazy (not decoded) until .load() is called.
        drop(first_pj);
        drop(first);
        release_hot_windows();
        let wait_end = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while observed.strong_count() > 0 && std::time::Instant::now() < wait_end {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert_eq!(observed.strong_count(), 0, "async packer + release_hot_windows must release page_json Arc");
        let cold_hit = h.window_for(&req, 0, Some("t1")).await.unwrap();
        assert!(cold_hit.page_source.try_loaded().is_none(), "post-trim window_for hit must leave page_json lazy");
        assert_eq!(cold_hit.page_size, 1);
        let cold_pj = cold_hit.page_source.load();
        assert_eq!(cold_pj["rows"].as_array().unwrap().len(), 1);
        let first_pj = cold_pj;
        let first_rows_fp = cold_hit.rows_fp;

        // Changing anchor must not return stale anchor
        let req_anchor = json!({"target": {"kind": "thread", "id": "t1"}, "anchor": {"id": "m1", "offset": 42}});
        let anchored = h.window_for(&req_anchor, 0, Some("t1")).await.unwrap();
        assert_eq!(anchored.window["anchor"], json!({"id": "m1", "offset": 42}));

        // Appending a new message must invalidate WINDOW_PAGE_CACHE immediately
        h.commit(&json!({"$":"MessagePosted","thread":"t1","msg":"m2","role":"assistant","text":"world","at":20})).await.unwrap();
        let after = h.window_for(&req, 0, Some("t1")).await.unwrap();
        let after_pj = after.page_source.load();
        assert!(!Arc::ptr_eq(&first_pj, &after_pj), "new message must invalidate WINDOW_PAGE_CACHE");
        assert_eq!(after_pj["rows"].as_array().unwrap().len(), 2);
        assert_ne!(first_rows_fp, after.rows_fp);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[tokio::test]
    async fn window_for_latest_context_cache_indexed_fallback_bot_sent_and_delete_parity() {
        let _cache_guard = WINDOW_CACHE_TEST.lock().await;
        clear_window_page_cache_for_test();
        let home = crate::plat::tmp::dir("win-latest-ctx");
        let mut lines = String::new();
        lines.push_str("{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"P\",\"root\":\"/tmp\",\"at\":1}\n");
        lines.push_str("{\"$\":\"ThreadCreated\",\"id\":\"t1\",\"project\":\"p1\",\"title\":\"T1\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1}\n");
        lines.push_str("{\"$\":\"ThreadCreated\",\"id\":\"t2\",\"project\":\"p1\",\"title\":\"T2\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1}\n");
        lines.push_str("{\"$\":\"MessagePosted\",\"thread\":\"t1\",\"msg\":\"u1\",\"role\":\"user\",\"text\":\"initial prompt\",\"at\":10}\n");
        lines.push_str("{\"$\":\"MessagePosted\",\"thread\":\"t1\",\"msg\":\"a1\",\"role\":\"assistant\",\"text\":\"initial answer\",\"at\":11}\n");
        for i in 0..3000u32 {
            lines.push_str(&format!(
                "{{\"$\":\"ActivityLogged\",\"thread\":\"t1\",\"act\":\"act{i}\",\"tone\":\"tool\",\"kind\":\"Bash\",\"summary\":\"cmd {i}\",\"at\":{}}}\n",
                20 + i
            ));
        }
        lines.push_str("{\"$\":\"MessagePosted\",\"thread\":\"t1\",\"msg\":\"a_blank\",\"role\":\"assistant\",\"text\":\"   \\n\",\"at\":4000}\n");
        std::fs::write(home.join("events.jsonl"), lines).unwrap();

        let cfg = crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let h = Hub::start(cfg, std::sync::Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let req = json!({"target": {"kind": "thread", "id": "t1"}});

        // Reference oracle: window_in with full Model::latest_context
        let oracle_for = |before: u64| {
            let h = h.clone();
            let req = req.clone();
            async move {
                let m = h.model().await;
                let (_, picks) = m.display_snap("t1", before).pick(32);
                let page = crate::model::Model::hydrate_page(&h.store, picks).unwrap();
                let ctx = m.latest_context(&h.store, "t1").unwrap();
                crate::present::window::window_in(&page, &ctx, &h.epoch, before, &req, false).unwrap()
            }
        };

        // 1. Cold miss on indexed thread: 1 page hydration + 1 recent-seq hydration (<= 2 store.get_many calls)
        h.store.reset_get_many_calls();
        let p1 = h.window_for(&req, 2000, Some("t1")).await.unwrap();
        let cold_indexed_calls = h.store.get_many_calls();
        assert!(cold_indexed_calls <= 2, "indexed cold window_for must take <= 2 get_many calls (got {cold_indexed_calls})");
        assert_eq!(p1.window["contextMessages"], json!(["a1", "u1"]));
        assert_eq!(*p1.window, oracle_for(2000).await);

        // 2. Warm LATEST_CONTEXT_CACHE across 20 distinct before != 0 scroll pages: 0 context get_many calls (<= 1 page call each)
        h.store.reset_get_many_calls();
        for k in 0..20u64 {
            let before = 1900 - k * 50;
            let out = h.window_for(&req, before, Some("t1")).await.unwrap();
            assert_eq!(out.window["contextMessages"], json!(["a1", "u1"]));
        }
        let warm_calls = h.store.get_many_calls();
        assert!(warm_calls <= 20, "20 warm scroll pages must do 0 context get_many calls (got {warm_calls} total calls)");

        // 3. Pre-checkpoint fallback: clear recent_assistant_seqs to simulate older ckpt/model.bin
        clear_window_page_cache_for_test();
        {
            let mut m = h.model.write().await;
            m.threads.get_mut("t1").unwrap().recent_assistant_seqs.clear();
        }
        h.store.reset_get_many_calls();
        let fb = h.window_for(&req, 1500, Some("t1")).await.unwrap();
        let fb_calls = h.store.get_many_calls();
        assert!(fb_calls <= 12, "pre-checkpoint progressive fallback must take <= 12 get_many calls (got {fb_calls})");
        assert_eq!(fb.window["contextMessages"], json!(["a1", "u1"]));
        assert_eq!(*fb.window, oracle_for(1500).await);
        // Immediate next scroll page hits LATEST_CONTEXT_CACHE with <= 1 get_many call (page only)
        h.store.reset_get_many_calls();
        let fb2 = h.window_for(&req, 1400, Some("t1")).await.unwrap();
        assert!(h.store.get_many_calls() <= 1, "post-fallback scroll must hit LATEST_CONTEXT_CACHE");
        assert_eq!(fb2.window["contextMessages"], json!(["a1", "u1"]));

        // 4. Stamp invalidation on append (including cross-thread sent) and on MessageDeleted
        h.commit(&json!({"$":"MessagePosted","thread":"t2","msg":"t:t1:sent_a2","role":"assistant","text":"cross-thread answer","at":5000})).await.unwrap();
        let after_sent = h.window_for(&req, 1400, Some("t1")).await.unwrap();
        assert_eq!(after_sent.window["contextMessages"], json!(["t:t1:sent_a2", "u1"]));
        assert_eq!(*after_sent.window, oracle_for(1400).await);

        h.commit(&json!({"$":"MessageDeleted","thread":"t2","msg":"t:t1:sent_a2","at":5001})).await.unwrap();
        let after_del = h.window_for(&req, 1400, Some("t1")).await.unwrap();
        assert_eq!(after_del.window["contextMessages"], json!(["a1", "u1"]));
        assert_eq!(*after_del.window, oracle_for(1400).await);

        // 5. bot == true with bot_private user messages: skips private user prompts and matches window_in(..., bot=true)
        let mut bot_lines = String::new();
        bot_lines.push_str("{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"P\",\"root\":\"/tmp\",\"at\":1}\n");
        bot_lines.push_str("{\"$\":\"ThreadCreated\",\"id\":\"bt\",\"project\":\"p1\",\"title\":\"Bot\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1}\n");
        bot_lines.push_str("{\"$\":\"MessagePosted\",\"thread\":\"bt\",\"msg\":\"u_vis\",\"role\":\"user\",\"text\":\"hey bot\",\"at\":10}\n");
        bot_lines.push_str("{\"$\":\"MessagePosted\",\"thread\":\"bt\",\"msg\":\"a_vis\",\"role\":\"assistant\",\"text\":\"hi person\",\"at\":11}\n");
        for i in 0..10u32 {
            bot_lines.push_str(&format!(
                "{{\"$\":\"MessagePosted\",\"thread\":\"bt\",\"msg\":\"u_priv{i}\",\"role\":\"user\",\"text\":\"[Backplane] internal note {i}\",\"at\":{}}}\n",
                20 + i
            ));
        }
        let bot_path = home.join("bot_events.jsonl");
        std::fs::write(&bot_path, bot_lines).unwrap();
        let bs = crate::store::Store::open(&bot_path).unwrap();
        let bm = crate::model::Model::build(&bs).unwrap();
        let (fu, fa) = hydrate_latest_from_recent(&bs, &bm.recent_user_seqs("bt"), &bm.recent_assistant_seqs("bt"), true);
        let packed = pack_latest_context(fu, fa);
        assert_eq!(packed.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["a_vis", "u_vis"]);
        let (_, bpicks) = bm.display_snap("bt", 4).pick(32);
        let bpage = crate::model::Model::hydrate_page(&bs, bpicks).unwrap();
        let all_bot_rows = crate::model::hydrate_rows(&bs, &bm.latest_context_ents("bt", usize::MAX), true).unwrap();
        let breq = json!({"target": {"kind": "bot", "id": "bt"}, "backendBefore": false});
        let w_packed = crate::present::window::window_in(&bpage, &packed, "ep", 4, &breq, true).unwrap();
        let w_full = crate::present::window::window_in(&bpage, &all_bot_rows, "ep", 4, &breq, true).unwrap();
        assert_eq!(w_packed, w_full);
        assert_eq!(w_packed["contextMessages"], json!(["a_vis", "u_vis"]));

        let _ = std::fs::remove_dir_all(&home);
    }

    #[tokio::test]
    async fn bench_view_page_latest_context_3000_entries_20_pages() {
        let _cache_guard = WINDOW_CACHE_TEST.lock().await;
        clear_window_page_cache_for_test();
        let home = crate::plat::tmp::dir("bench-latest-ctx");
        let mut lines = String::new();
        lines.push_str("{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"P\",\"root\":\"/tmp\",\"at\":1}\n");
        lines.push_str("{\"$\":\"ThreadCreated\",\"id\":\"t1\",\"project\":\"p1\",\"title\":\"T1\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1}\n");
        lines.push_str("{\"$\":\"MessagePosted\",\"thread\":\"t1\",\"msg\":\"u1\",\"role\":\"user\",\"text\":\"build full board layout\",\"at\":10}\n");
        for i in 0..2900u32 {
            lines.push_str(&format!(
                "{{\"$\":\"ActivityLogged\",\"thread\":\"t1\",\"act\":\"act{i}\",\"tone\":\"tool\",\"kind\":\"Bash\",\"summary\":\"tool call {i}: running kicad drc check on layer F.Cu\",\"at\":{}}}\n",
                20 + i
            ));
        }
        lines.push_str("{\"$\":\"MessagePosted\",\"thread\":\"t1\",\"msg\":\"a1\",\"role\":\"assistant\",\"text\":\"all checks passed\",\"at\":4000}\n");
        std::fs::write(home.join("events.jsonl"), lines).unwrap();

        let cfg = crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let h = Hub::start(cfg, std::sync::Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let req = json!({"target": {"kind": "thread", "id": "t1"}});
        let befores: Vec<u64> = (0..20u64).map(|k| 2500 - k * 80).collect();

        // Simulate BEFORE (old uncached chunks(16) full-thread scan repeated on each of 20 scroll pages)
        let old_store = crate::store::Store::open(&home.join("events.jsonl")).unwrap();
        let all_ents = { let m = h.model().await; m.latest_context_ents("t1", usize::MAX) };
        old_store.reset_get_many_calls();
        let t_old = std::time::Instant::now();
        for _ in &befores {
            let (mut hu, mut ha) = (false, false);
            for chunk in all_ents.chunks(16) {
                let rows = crate::model::hydrate_rows(&old_store, chunk, true).unwrap();
                for r in rows {
                    if hu && ha { break; }
                    if r.kind == "msg" && r.role == "user" { hu = true; }
                    else if r.kind == "msg" && r.role == "assistant" && !r.text.trim().is_empty() { ha = true; }
                }
                if hu && ha { break; }
            }
            std::hint::black_box((hu, ha));
        }
        let old_ms = t_old.elapsed().as_secs_f64() * 1000.0;
        let old_calls = old_store.get_many_calls();

        // AFTER (A): Indexed recent_*_seqs + LATEST_CONTEXT_CACHE across 20 scroll pages
        clear_window_page_cache_for_test();
        h.store.reset_get_many_calls();
        let t_idx = std::time::Instant::now();
        for &b in &befores {
            let out = h.window_for(&req, b, Some("t1")).await.unwrap();
            assert_eq!(out.window["contextMessages"], json!(["a1", "u1"]));
        }
        let idx_ms = t_idx.elapsed().as_secs_f64() * 1000.0;
        let idx_calls = h.store.get_many_calls();

        // AFTER (B): Cold-checkpoint fallback (empty recent_user_seqs) + LATEST_CONTEXT_CACHE across 20 scroll pages
        clear_window_page_cache_for_test();
        {
            let mut m = h.model.write().await;
            m.threads.get_mut("t1").unwrap().recent_user_seqs.clear();
        }
        h.store.reset_get_many_calls();
        let t_fb = std::time::Instant::now();
        for &b in &befores {
            let out = h.window_for(&req, b, Some("t1")).await.unwrap();
            assert_eq!(out.window["contextMessages"], json!(["a1", "u1"]));
        }
        let fb_ms = t_fb.elapsed().as_secs_f64() * 1000.0;
        let fb_calls = h.store.get_many_calls();

        eprintln!(
            "VIEW_PAGE_LATEST_CTX_BENCH (2902 entries, 20 scroll pages): BEFORE_chunks16_uncached={old_ms:.2}ms ({old_calls} get_many) | AFTER_indexed+cache={idx_ms:.2}ms ({idx_calls} get_many) | AFTER_cold_ckpt_fallback+cache={fb_ms:.2}ms ({fb_calls} get_many)"
        );
        assert!(idx_calls <= 21, "indexed+cache must do <= 21 get_many calls total (got {idx_calls})");
        assert!(fb_calls <= 32, "cold_ckpt_fallback+cache must do <= 32 get_many calls total (got {fb_calls})");
        let _ = std::fs::remove_dir_all(&home);
    }
}

#[cfg(test)]
mod read_tests {
    use super::*;
    #[test] fn a_log_line_has_its_type_whatever_the_spacing() {
        assert_eq!(event_type(r#"{"$":"ThreadCreated","id":"t1"}"#), Some("ThreadCreated"));
        assert_eq!(event_type(r#"{"$": "ThreadCreated", "id": "t1"}"#), Some("ThreadCreated"));
        assert_eq!(event_type(r#"  { "$" : "ProjectCreated" , "id":"p"}"#), Some("ProjectCreated"));
        assert_eq!(event_type(r#"{"id":"t1","$":"ThreadCreated"}"#), None, "the type is the first field, as the hub writes it");
        assert_eq!(event_type("not json"), None);
        assert_eq!(event_type(r#"{"$":5}"#), None);
        assert_eq!(event_type(""), None);
    }
    #[test] fn client_supplied_hub_fields_are_stripped() {
        let mut p = json!({"target": {"kind": "thread", "id": "t1"}, "window": {"ids": ["x"]}, "page": {"rows": []}, "reads": [1], "local": {"a": "b"}, "wants": [2], "designDesktop": 3, "noOverlay": true, "session": {}});
        assert_eq!(design_desktop(true, &json!({"kind":"desktop"}), 2), Some(2));
        assert_eq!(design_desktop(false, &json!({"kind":"desktop"}), 2), None);
        assert_eq!(design_desktop(true, &json!({"kind":"mobile"}), 2), None);
        strip_hub_owned(&mut p);
        assert_eq!(p, json!({"target": {"kind": "thread", "id": "t1"}, "session": {}}));
    }
    #[test] fn an_unavailable_presenter_is_retryable_and_the_others_are_not() {
        let e = unavailable(&json!(5));
        assert_eq!((e["error"]["code"].as_str(), e["error"]["retryable"].as_bool(), e["id"].as_u64()), (Some("PRESENTER_UNAVAILABLE"), Some(true), Some(5)));
        assert_eq!(error(&json!(5), "STALE_VIEW")["error"]["retryable"], json!(false));
    }
    #[test] fn the_policys_verdicts_become_errors() {
        assert_eq!(policy_error(&json!({"refused": true})), Some("INVALID_REQUEST"));
        assert_eq!(policy_error(&json!({"stale": true})), Some("STALE_VIEW"));
        assert_eq!(policy_error(&json!({"remoteReady": true, "stale": false})), None);
        assert_eq!(policy_error(&json!({"remoteReady": true})), None);
    }
    // Hub.autosettle.read_view: view.open reads; view.update and view.page do not; a mirror does not
    #[test] fn only_a_view_open_of_a_local_thread_acknowledges() {
        assert!(acknowledges("view.open", false));
        assert!(!acknowledges("view.open", true));
        for m in ["view.update", "view.page", "view.action", "view.search", "view.message"] { assert!(!acknowledges(m, false), "{m}") }
    }

    #[test] fn split_str_by_chars_matches_vec_char_chunks_for_utf8() {
        assert!(split_str_by_chars("", 5).is_empty());
        assert!(split_str_by_chars("abc", 0).is_empty());
        for sample in [
            "abcdef",
            "héllo🌍world🚀日本語テスト!",
            "a",
            "🦀🦀🦀🦀🦀",
        ] {
            for limit in [1, 2, 3, 5, 64] {
                let got = split_str_by_chars(sample, limit);
                let chars: Vec<char> = sample.chars().collect();
                let want: Vec<String> = chars.chunks(limit).map(|c| c.iter().collect()).collect();
                assert_eq!(got, want.iter().map(String::as_str).collect::<Vec<_>>(), "sample={sample:?} limit={limit}");
            }
        }
    }

    #[test] fn composer_popup_computes_all_sigils_and_slash_sub_30ms() {
        let mut st = crate::state::State::new();
        for p in 0..20usize {
            st.apply_line(&json!({"$":"ProjectCreated","id":format!("p{p}"),"title":format!("Project Alpha {p}"),"root":format!("/tmp/proj-{p}"),"at":100 + p}).to_string());
        }
        for i in 0..500usize {
            st.apply_line(&json!({"$":"ThreadCreated","id":format!("t-{i:04}"),"project":format!("p{}", i % 20),"title":format!("Board layout rev {i}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1000 + i}).to_string());
        }
        st.apply_line(&json!({"$":"BotSet","id":"b1","name":"Helper","thread":"t-bot-1","persona":"helper bot","look":0,"color":"blue","at":500}).to_string());
        st.apply_line(&json!({"$":"RoomSet","id":"r1","name":"Hardware Lab","kind":"room","members":"b1","at":501}).to_string());
        st.rebuild_pebble_index();
        // Pre-warm the skills popup cache for t-0001's project root, matching production's
        // view.open pre-warm so a cold filesystem scan (when another test in the binary set
        // skills::ENV) does not get charged to the warm composer.popup latency budget.
        let _ = composer::mention::rows_at(&st, "t-0001", "$", 1);
        for (draft, want_non_empty) in [
            ("%", true),
            ("@", true),
            (">", true),
            ("#", true),
            ("/", true),
            ("$", false),
            ("&", false),
            ("~", false),
        ] {
            let caret = slash::clamp_caret(draft, draft.len());
            let mut best_ms = f64::INFINITY;
            let mut rows = Value::Null;
            // Measure warm lookup; retry once if a concurrent test invalidated POPUP_CACHE
            // or preempted the thread mid-call.
            for _ in 0..2 {
                let t0 = std::time::Instant::now();
                rows = if slash::typing_at(draft, caret) {
                    composer::slash_rows_at(true, draft, caret)
                } else {
                    Value::Array(composer::mention::rows_at(&st, "t-0001", draft, caret))
                };
                best_ms = best_ms.min(t0.elapsed().as_secs_f64() * 1000.0);
                if best_ms < 30.0 { break; }
            }
            assert!(best_ms < 30.0, "sigil '{draft}' took {best_ms:.2} ms (limit 30 ms)");
            if want_non_empty {
                assert!(!rows.as_array().unwrap().is_empty(), "sigil '{draft}' must return rows");
            }
        }
    }

    #[test]
    fn perf_view_delta_packed_microbench() {
        use crate::present::screen::{CoreFields, InvValues, SidebarMap, SnapFields};
        use crate::presenter::DeferredEntries;
        use crate::retained::{Originals, Packed};

        // 1. Streaming tail update: oe.base_id == ne.base_id, 64-entry Packed::timeline base (~120 KB JSON)
        let rows: Vec<Value> = (0..64).map(|i| {
            let chunk = "Analysis of power rail impedance, decoupling network, and trace geometry. ".repeat(24);
            json!({"id": format!("m{i}"), "kind": if i % 2 == 0 { "user" } else { "assistant" }, "text": format!("Msg {i}: {chunk}"), "blocks": [{"t": "p", "text": chunk}], "images": [], "stamp": "12:00"})
        }).collect();
        let base_packed = Arc::new(Packed::timeline(rows));
        let tail_old = vec![Arc::new(json!({"id": "@working:t1", "kind": "assistant", "text": "Working on step 1", "blocks": [], "images": [], "stamp": ""}))];
        let tail_new = vec![Arc::new(json!({"id": "@working:t1", "kind": "assistant", "text": "Working on step 2 — streaming delta text", "blocks": [], "images": [], "stamp": ""}))];
        let old_entries = DeferredEntries { base_id: 42, base: base_packed.clone(), tail: tail_old };
        let new_entries = DeferredEntries { base_id: 42, base: base_packed.clone(), tail: tail_new };
        let body_shell = json!({"shown": {"thread": {"id": "t1", "entries": null, "pickerAgents": null}}, "window": {"remaining": 0}, "session": {"sel": "t1"}});
        let ctx_stream = crate::delta::SnapDiffCtx {
            old_snap: None, new_snap: None,
            old_bots_in_body: false, new_bots_in_body: false, skip_inv: true,
            old_picker_agents: None, new_picker_agents: None,
            old_thread_entries: Some(&old_entries), new_thread_entries: Some(&new_entries),
            old_viewer_mech: None, new_viewer_mech: None,
            old_project_page: None, new_project_page: None,
            old_window: None, new_window: None,
        };
        let iters_stream = 200usize;
        let t0 = std::time::Instant::now();
        for _ in 0..iters_stream {
            let ops = crate::delta::diff_with_snaps(&body_shell, &body_shell, &ctx_stream).unwrap();
            assert_eq!(ops.len(), 1);
            std::hint::black_box(ops);
        }
        let stream_us = t0.elapsed().as_secs_f64() * 1e6 / iters_stream as f64;

        // 2. Sidebar SnapFields diff (old_snap != new_snap) + keep_sent/demote with picker_agents
        let make_sidebar_map = |rev: usize| -> (serde_json::Map<String, Value>, serde_json::Map<String, Value>) {
            let mut core = serde_json::Map::new();
            let sections: Vec<Value> = (0..120).map(|i| json!({
                "id": format!("sec-{i}"), "key": format!("sec-{i}"), "title": format!("Project Section {i}"),
                "ago": if i == 0 { format!("{rev}s") } else { "5m".into() },
                "threads": (0..4).map(|j| json!({"id": format!("t-{i}-{j}"), "title": format!("Thread {i}/{j} layout review"), "ago": "2m", "running": false})).collect::<Vec<_>>()
            })).collect();
            core.insert("sections".into(), Value::Array(sections));
            core.insert("bots".into(), json!([]));
            core.insert("machines".into(), json!([]));
            core.insert("sideTabs".into(), json!([]));
            core.insert("active".into(), json!([]));
            core.insert("activeSettled".into(), json!([]));
            core.insert("legacy".into(), json!([]));
            core.insert("conversationHistory".into(), json!([]));
            core.insert("olderProjects".into(), json!([]));

            let mut snap = serde_json::Map::new();
            let projects: Vec<Value> = (0..120).map(|i| json!({
                "id": format!("p-{i}"), "key": format!("p-{i}"), "title": format!("Hardware Project {i}"),
                "badge": if i == 0 { rev } else { 0 }, "open": i < 5
            })).collect();
            snap.insert("projects".into(), Value::Array(projects));
            snap.insert("sidebarPages".into(), json!({"projects": 0}));
            (core, snap)
        };
        let jump_arr = Value::Array((0..200).map(|i| json!({"id": format!("t-{i}"), "label": format!("Jump target {i}"), "project": format!("p-{}", i % 40)})).collect());
        let inv = Arc::new(InvValues { rooms: Arc::new(json!([])), groups_to: Arc::new(json!({})), jump: Packed::from(jump_arr) });
        let make_snap = |id: u64, rev: usize| -> Arc<SnapFields> {
            let (cm, sm) = make_sidebar_map(rev);
            let core = Arc::new(CoreFields { id, fields: SidebarMap::from(cm), first_bot_name: None });
            Arc::new(SnapFields { charge: Default::default(), id, inv_id: 1, fields: SidebarMap::from(sm), core: Some(core), inv: Some(inv.clone()), first_bot_name: None })
        };
        let t_pack = std::time::Instant::now();
        let snap1 = make_snap(1, 1);
        let snap2 = make_snap(2, 2);
        let pack_ms = t_pack.elapsed().as_secs_f64() * 1e3 / 2.0;

        let picker_agents = Arc::new(json!({
            "claude": {"ok": true, "models": (0..60).map(|i| json!({"value": format!("model-{i}"), "label": format!("Model {i}"), "note": "fast", "efforts": ["low","medium","high"]})).collect::<Vec<_>>()},
            "codex": {"ok": true, "models": (0..40).map(|i| json!({"value": format!("gpt-{i}"), "label": format!("GPT {i}"), "note": "reasoning"})).collect::<Vec<_>>()}
        }));
        let mut conn = Conn {
            local_view_socket: false, sent: Vec::new(), client: 0, gen: "1".into(),
            view_id: "1:1".into(), target: json!({"kind": "thread", "id": "t1"}), cbor: true, lastrev: 0,
        };
        let make_result = || json!({
            "remoteReady": true,
            "shown": {
                "projects": null, "sidebarPages": null, "rooms": null, "bots": null, "machines": null,
                "sections": null, "sideTabs": null, "jump": null, "groupsTo": null, "active": null,
                "activeSettled": null, "legacy": null, "conversationHistory": null, "olderProjects": null,
                "thread": {"id": "t1", "entries": null, "pickerAgents": null}
            },
            "window": {"remaining": 0},
            "session": {"sel": "t1"}
        });
        // Prime rev 1 and rev 2
        let p1 = json!({"requestRevision": 1, "viewDelta": {"version": 1, "token": ""}});
        let _ = Hub::delta_reply(&mut conn, &p1, make_result(), Some(snap1.clone()), false, 1, Some((10, picker_agents.clone())), Some(old_entries.clone()), None, None, None);
        let p2 = json!({"requestRevision": 2, "viewDelta": {"version": 1, "token": "1"}});
        let _ = Hub::delta_reply(&mut conn, &p2, make_result(), Some(snap2.clone()), false, 1, Some((10, picker_agents.clone())), Some(new_entries.clone()), None, None, None);

        // Measure steady-state delta_reply with alternating old_snap != new_snap + picker_agents + demote
        let iters_delta = 100usize;
        let t1 = std::time::Instant::now();
        for k in 0..iters_delta {
            let rev = (k + 3) as u64;
            let base_tok = (rev - 1).to_string();
            let p = json!({"requestRevision": rev, "viewDelta": {"version": 1, "token": base_tok}});
            let snap = if k % 2 == 0 { snap1.clone() } else { snap2.clone() };
            let ents = if k % 2 == 0 { old_entries.clone() } else { new_entries.clone() };
            let mut orig = Originals::default();
            let out = orig.run(|| Hub::delta_reply(&mut conn, &p, make_result(), Some(snap), false, 1, Some((10, picker_agents.clone())), Some(ents), None, None, None));
            assert!(out["viewDelta"]["ops"].is_array());
            std::hint::black_box(out);
        }
        let delta_snap_ms = t1.elapsed().as_secs_f64() * 1e3 / iters_delta as f64;

        // Measure rev-2 pipelined token offer (hits demoted Picture::Shell vs Picture::Previous::thaw)
        let iters_stale = 100usize;
        let t2 = std::time::Instant::now();
        for k in 0..iters_stale {
            let rev = (iters_delta + k + 3) as u64;
            let base_tok = (rev - 2).to_string();
            let p = json!({"requestRevision": rev, "viewDelta": {"version": 1, "token": base_tok}});
            let snap = if k % 2 == 0 { snap1.clone() } else { snap2.clone() };
            let out = Hub::delta_reply(&mut conn, &p, make_result(), Some(snap), false, 1, Some((10, picker_agents.clone())), Some(new_entries.clone()), None, None, None);
            assert!(out["viewDelta"]["ops"].is_array());
            std::hint::black_box(out);
        }
        let delta_stale_ms = t2.elapsed().as_secs_f64() * 1e3 / iters_stale as f64;

        // 3. store.get_many / RowCache under 2 active threads (32 rows each, ~8 KB/row = ~512 KB working set)
        let d = crate::plat::tmp::dir("bench-rowcache");
        let path = d.join("events.jsonl");
        let msg_body = "Detailed PCB review note covering impedance, ground return path, and via stitching. ".repeat(90);
        let mut raw = String::new();
        raw.push_str("{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"P\",\"root\":\"\",\"at\":1}\n");
        raw.push_str("{\"$\":\"ThreadCreated\",\"id\":\"ta\",\"project\":\"p1\",\"title\":\"A\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1}\n");
        raw.push_str("{\"$\":\"ThreadCreated\",\"id\":\"tb\",\"project\":\"p1\",\"title\":\"B\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1}\n");
        for i in 0..128u64 {
            let th = if i % 2 == 0 { "ta" } else { "tb" };
            raw.push_str(&json!({"$":"MessagePosted","thread":th,"msg":format!("m{i}"),"role":"assistant","text":format!("{i}: {msg_body}"),"at":100 + i}).to_string());
            raw.push('\n');
        }
        std::fs::write(&path, raw).unwrap();
        let store = crate::store::Store::open(&path).unwrap();
        let model = crate::model::Model::open(&store).unwrap();
        let picks_a = model.page_picks("ta", 0, 32);
        let picks_b = model.page_picks("tb", 0, 32);
        // Warmup once
        let _ = crate::model::Model::hydrate_page(&store, picks_a.clone()).unwrap();
        let _ = crate::model::Model::hydrate_page(&store, picks_b.clone()).unwrap();
        store.reset_get_many_calls();
        let iters_store = 100usize;
        let t3 = std::time::Instant::now();
        for _ in 0..iters_store {
            let pa = crate::model::Model::hydrate_page(&store, picks_a.clone()).unwrap();
            let pb = crate::model::Model::hydrate_page(&store, picks_b.clone()).unwrap();
            std::hint::black_box((pa, pb));
        }
        let store_ms = t3.elapsed().as_secs_f64() * 1e3 / (iters_store * 2) as f64;
        let gm_calls = store.get_many_calls();
        let _ = std::fs::remove_dir_all(&d);

        eprintln!(
            "PERF_VIEW_DELTA_PACKED: stream_tail={stream_us:.1}us | sidebar_pack={pack_ms:.3}ms | delta_snap_diff={delta_snap_ms:.3}ms | delta_rev_minus_2={delta_stale_ms:.3}ms | hydrate_2threads={store_ms:.3}ms (get_many_calls={gm_calls}/{})",
            iters_store * 2
        );
    }

    /// Microbenchmark for the 4 live 0945fc8fc0 hotspots:
    /// 1) `usage_and_chip` on cache miss (active streaming thread) vs old `combo_of` + `models::info()` re-parse
    /// 2) `present.fleet.now` `log_level::load_cached` (stale-while-revalidate) vs sync `load` disk I/O
    /// 3) `present.unified` `Packed::from_hot` + `from_hot_batch` (async) vs sync `Packed::from` on 10k-thread `jump` + `sections`
    /// 4) `view.window_for` `WindowValue::pair` (async) vs sync `Packed::from_ref` on a 32-row page
    /// 5) `rpc.desk.look` (async read-mark commit) vs sync `commit_many` (`fdatasync`)
    #[tokio::test(flavor = "multi_thread")]
    async fn perf_usage_fleet_window_desk_bench() {
        use crate::retained::Packed;

        // 1. usage_and_chip on cache miss (active streaming thread, bound saved account, non-UTC tz)
        let now = 1_794_175_561u64;
        let mut st = crate::state::State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/p","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Active","env":"local","provider":"claude","model":"claude-opus-5-5","at":1}));
        st.apply(&json!({"$":"TurnChanged","thread":"t1","state":"running","at":now - 10}));
        st.apply(&json!({"$":"SettingSet","key":"person.tz","value":"America/New_York","at":2}));
        st.apply(&json!({"$":"SettingSet","key":"tz.rule.America/New_York","value":"EST5EDT,M3.2.0,M11.1.0","at":2}));
        let inv = json!({
            "version": 1, "revision": 1,
            "profiles": (0..12).map(|i| json!({
                "id": format!("prof-{i}"), "provider": "claude", "label": format!("user{i}@example.com"),
                "epoch": 2, "state": "connected", "identity": {"email": format!("user{i}@example.com")},
                "allowance": {"state": "ok", "windows": [
                    {"scope": "five_hour", "label": "5-hour", "used_percent": 42.0, "resets_at": now + 3600},
                    {"scope": "seven_day", "label": "Weekly", "used_percent": 64.0, "resets_at": now + 86400}
                ]}
            })).collect::<Vec<_>>()
        });
        st.apply(&json!({"$":"SettingSet","key":"accounts.inventory","value":inv.to_string(),"at":2}));
        st.apply(&json!({"$":"SettingSet","key":"account.thread.t1.claude","value":"{\"id\":\"prof-7\",\"epoch\":2}","at":2}));
        st.apply(&json!({"$":"SettingSet","key":"tok.t.t1","value":"12/50000/120000/5000/15000/0/1234567890/12/12","at":2}));
        st.apply(&json!({"$":"SettingSet","key":"usage.t1","value":"48000/200000","at":2}));

        // Before baseline: old combo_of path (re-parsing models::info() + accounts.inventory twice + person_zone + combo JSON)
        let usage_iters = 200usize;
        let t0 = std::time::Instant::now();
        for _ in 0..usage_iters {
            let info: Value = serde_json::from_str(&crate::settings::models::info()).unwrap_or(Value::Null);
            let inv_a: Value = serde_json::from_str(st.settings.get("accounts.inventory").unwrap()).unwrap();
            let inv_b: Value = serde_json::from_str(st.settings.get("accounts.inventory").unwrap()).unwrap();
            let zone = crate::present::tz::Rule::parse("EST5EDT,M3.2.0,M11.1.0").unwrap();
            let p = inv_a["profiles"].as_array().unwrap().iter().find(|p| p["id"] == "prof-7").unwrap();
            let mut snap = p["allowance"].clone();
            snap["provider"] = json!("claude");
            let p2 = inv_b["profiles"].as_array().unwrap().iter().find(|p| p["id"] == "prof-7").unwrap();
            let c = crate::present::keys::combo(&snap, "claude", "claude-opus-5-5", "high", "", (p2["label"].as_str().unwrap(), "", true), &zone, now);
            std::hint::black_box((info, c));
        }
        let usage_before_us = t0.elapsed().as_secs_f64() * 1e6 / usage_iters as f64;

        // After: usage_and_chip forced cache miss on every iteration (simulating active turn.live.* streaming)
        let t0 = std::time::Instant::now();
        for i in 0..usage_iters {
            st.apply(&json!({"$":"SettingSet","key":"turn.live.t1","value":format!("{}/100/0/0/10", i + 1),"at":now}));
            std::hint::black_box(crate::present::keys::usage_and_chip(&st, "t1", now));
        }
        let usage_after_us = t0.elapsed().as_secs_f64() * 1e6 / usage_iters as f64;

        // 2. present.fleet.now: log_level::load (sync disk read) vs log_level::load_cached (stale-while-revalidate)
        let home = crate::plat::tmp::dir("bench-log-level");
        crate::update::log_level::save(&home, &crate::update::log_level::LogLevelFile {
            write_level: 1, floor_level: 1, good_since_ms: 1000, min_version: None,
        }).unwrap();
        let fleet_iters = 500usize;
        let t0 = std::time::Instant::now();
        for _ in 0..fleet_iters {
            std::hint::black_box(crate::update::log_level::load(&home).unwrap());
        }
        let fleet_before_us = t0.elapsed().as_secs_f64() * 1e6 / fleet_iters as f64;
        let t0 = std::time::Instant::now();
        for _ in 0..fleet_iters {
            std::hint::black_box(crate::update::log_level::load_cached(&home).unwrap());
        }
        let fleet_after_us = t0.elapsed().as_secs_f64() * 1e6 / fleet_iters as f64;
        let _ = std::fs::remove_dir_all(&home);

        // 3. present.unified: 10k-thread jump + sections sync Packed::from vs async Packed::from_hot / from_hot_batch
        let jump_val = Value::Array((0..10_000).map(|i| json!({
            "id": format!("h|t{i}"), "title": format!("Thread {i} optimizing KiCad placement and routing"),
            "project": format!("Project {}", i % 93), "ago": "2h", "status": "idle"
        })).collect());
        let sections_val = Value::Array((0..93).map(|p| json!({
            "id": format!("p{p}"), "title": format!("Project {p}"),
            "rows": (0..12).map(|j| json!({"id": format!("h|t{p}-{j}"), "title": format!("Thread {p}-{j}"), "ago": "5m"})).collect::<Vec<_>>()
        })).collect());
        let pack_iters = 10usize;
        let sync_inputs: Vec<(Value, Value)> = (0..pack_iters).map(|_| (jump_val.clone(), sections_val.clone())).collect();
        let async_inputs: Vec<(Value, serde_json::Map<String, Value>)> = (0..pack_iters).map(|_| {
            let mut m = serde_json::Map::new();
            m.insert("sections".into(), sections_val.clone());
            (jump_val.clone(), m)
        }).collect();
        let t0 = std::time::Instant::now();
        let mut sync_out = Vec::with_capacity(pack_iters);
        for (jv, sv) in sync_inputs {
            sync_out.push((Packed::from(jv), Packed::from(sv)));
        }
        let pack_before_ms = t0.elapsed().as_secs_f64() * 1e3 / pack_iters as f64;
        drop(sync_out);
        let t0 = std::time::Instant::now();
        let mut async_out = Vec::with_capacity(pack_iters);
        for (jv, sm) in async_inputs {
            async_out.push((Packed::from_hot(jv), Packed::from_hot_batch(sm)));
        }
        let pack_after_ms = t0.elapsed().as_secs_f64() * 1e3 / pack_iters as f64;
        drop(async_out);

        // 4. view.window_for: WindowValue sync Packed::from_ref vs async WindowValue::pair on 32-row page (~320 KB)
        let page_arc = Arc::new(json!({
            "thread": "t1", "before": 0, "below": 32, "above": 0, "backendBefore": false,
            "rows": (0..32).map(|i| json!({
                "id": format!("m{i}"), "kind": "msg", "role": "assistant", "at": now + i,
                "text": format!("Row {i}: {}", "Detailed tool output and diff hunk context line.\n".repeat(180))
            })).collect::<Vec<_>>()
        }));
        let win_arc = Arc::new(json!({
            "ids": (0..32).map(|i| format!("m{i}")).collect::<Vec<_>>(),
            "messageIds": (0..32).map(|i| format!("m{i}")).collect::<Vec<_>>(),
            "historyUnits": (0..32).map(|i| json!({"id": format!("m{i}"), "text": "x".repeat(400)})).collect::<Vec<_>>(),
            "remaining": 0, "total": 32
        }));
        let win_iters = 20usize;
        let t0 = std::time::Instant::now();
        for _ in 0..win_iters {
            let pw = Packed::from_ref(&win_arc);
            let pp = Packed::from_ref(&page_arc);
            std::hint::black_box((pw, pp));
        }
        let win_before_ms = t0.elapsed().as_secs_f64() * 1e3 / win_iters as f64;
        let w_exp = crate::json_budget::weight(&win_arc);
        let p_exp = crate::json_budget::weight(&page_arc);
        let t0 = std::time::Instant::now();
        for _ in 0..win_iters {
            let pair = WindowValue::pair(&win_arc, w_exp, &page_arc, p_exp);
            std::hint::black_box(pair);
        }
        let win_after_ms = t0.elapsed().as_secs_f64() * 1e3 / win_iters as f64;

        // 5. rpc.desk.look: async read-mark commit vs sync commit_many (fdatasync)
        let n = crate::net::peering::tests::node_extra("bench-desk-look", false, false, None).await;
        let hub = n.hub.clone();
        let _pol = crate::statehost::start_unshared(hub.clone());
        for _ in 0..100 {
            if crate::statehost::booted(&hub) { break; }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let _desks = crate::settings::alerts::start(&hub);
        hub.commit(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/p","at":1})).await.unwrap();
        let (mut c1, _) = hub.connect(false);
        let _o1 = hub.attach(c1.client);
        let desk_iters = 20usize;
        for i in 0..desk_iters {
            hub.commit_many(&[
                json!({"$":"ThreadCreated","id":format!("dt{i}"),"project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
                json!({"$":"MessagePosted","thread":format!("dt{i}"),"msg":format!("dm{i}"),"role":"assistant","text":"Done.","at":2}),
            ]).await.unwrap();
        }
        let t0 = std::time::Instant::now();
        for i in 0..desk_iters {
            let ev = json!({"$":"SettingSet","key":format!("autosettle.read.sync{i}"),"value":format!("dm{i}"),"at":now});
            hub.commit_many(&[ev]).await.unwrap();
        }
        let desk_before_ms = t0.elapsed().as_secs_f64() * 1e3 / desk_iters as f64;
        let t0 = std::time::Instant::now();
        for i in 0..desk_iters {
            let r = hub.request(&mut c1, &json!({"id":i+1,"m":"desk.look","p":{"thread":format!("dt{i}"),"focused":true}})).await;
            assert_eq!(r[0]["ok"], true);
        }
        let desk_after_ms = t0.elapsed().as_secs_f64() * 1e3 / desk_iters as f64;

        eprintln!(
            "PERF_4_HOTSPOTS:\n  1. usage_and_chip (miss): {usage_before_us:.1}us -> {usage_after_us:.1}us ({:.1}x)\n  2. fleet log_level read:  {fleet_before_us:.1}us -> {fleet_after_us:.1}us ({:.1}x)\n  3. unified Packed (10k):  {pack_before_ms:.3}ms -> {pack_after_ms:.3}ms ({:.1}x)\n  4. window_for WindowVal:  {win_before_ms:.3}ms -> {win_after_ms:.3}ms ({:.1}x)\n  5. rpc.desk.look commit:  {desk_before_ms:.3}ms -> {desk_after_ms:.3}ms ({:.1}x)",
            usage_before_us / usage_after_us.max(0.001),
            fleet_before_us / fleet_after_us.max(0.001),
            pack_before_ms / pack_after_ms.max(0.0001),
            win_before_ms / win_after_ms.max(0.0001),
            desk_before_ms / desk_after_ms.max(0.0001),
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pending_snap_promotes_hot_packed_and_settles_bytes_for_view_delta() {
        use crate::present::screen::{SidebarMap, SnapFields, SNAP_SHOWN_KEYS};
        use crate::retained::release_hot_packed;

        let make_sidebar_map = |tick: usize| {
            let mut m = Map::new();
            m.insert("projects".into(), Value::Array((0..120).map(|i| json!({
                "key": format!("p{i}"), "title": format!("Project {i}"), "running": i == (tick % 120),
                "threads": (0..4).map(|j| json!({"key": format!("t{i}-{j}"), "title": format!("Thread {i}-{j}"), "state": "idle"})).collect::<Vec<_>>()
            })).collect()));
            m.insert("conversationHistory".into(), Value::Array((0..160).map(|i| json!({
                "key": format!("ch{i}"), "title": format!("Recent conversation {i}"), "project": format!("p{}", i % 120), "at": 1000 + i
            })).collect()));
            m.insert("olderProjects".into(), Value::Array((0..100).map(|i| json!({
                "key": format!("op{i}"), "title": format!("Older project {i}"), "count": i + 1
            })).collect()));
            m.insert("bots".into(), Value::Array((0..30).map(|i| json!({
                "key": format!("b{i}"), "name": format!("Bot {i}"), "state": "idle", "summary": "Standing by for updates"
            })).collect()));
            m.insert("active".into(), Value::Array((0..40).map(|i| json!({
                "key": format!("a{i}"), "title": format!("Active thread {i} tick {tick}"), "running": true
            })).collect()));
            m.insert("activeSettled".into(), Value::Array((0..40).map(|i| json!({
                "key": format!("as{i}"), "title": format!("Settled thread {i}"), "done": true
            })).collect()));
            m.insert("sections".into(), Value::Array((0..20).map(|i| json!({
                "key": format!("s{i}"), "title": format!("Section {i}"), "count": i
            })).collect()));
            m
        };

        let make_snap = |id: u64, tick: usize| {
            Arc::new(SnapFields {
                charge: Default::default(),
                id,
                inv_id: 1,
                fields: SidebarMap::from(make_sidebar_map(tick)),
                core: None,
                inv: None,
                first_bot_name: Some("Bot 0".into()),
            })
        };

        let make_result = || {
            let mut shown = Map::new();
            for &k in SNAP_SHOWN_KEYS { shown.insert(k.into(), Value::Null); }
            shown.insert("thread".into(), json!({"id": "t1", "title": "T1", "entries": Value::Null}));
            json!({"remoteReady": true, "shown": Value::Object(shown), "session": {"sel": "t1"}, "window": {}, "overlay": null})
        };

        // 1. SnapFields::bytes() must NOT freeze an unsettled Pending estimate in OnceLock.
        let s0 = make_snap(1, 0);
        let _pending_bytes = s0.bytes();
        // Wait for background spawn_blocking compression to finish.
        for _ in 0..200 {
            if !s0.has_pending() { break; }
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
        assert!(!s0.has_pending(), "background pack should settle");
        let settled_bytes = s0.bytes();
        assert!(settled_bytes > 0 && settled_bytes < 128 << 10, "settled compressed bytes should be compact, got {settled_bytes}");
        assert_eq!(s0.bytes(), settled_bytes, "settled bytes cached in OnceLock");

        // 2. Verify `same_stream` skips unchanged fields even when `old_snap` is settled (Deflated,
        //    HOT_PACKED empty) and `new_snap` is freshly created (`Packed::Pending`).
        let s1 = make_snap(2, 1);
        assert!(s0.same_stream("conversationHistory", &s1), "unchanged Pending field must match settled old_snap via digest");
        assert!(s0.same_stream("olderProjects", &s1));
        assert!(s0.same_stream("bots", &s1));
        assert!(s0.same_stream("activeSettled", &s1));
        assert!(s0.same_stream("sections", &s1));
        assert!(!s0.same_stream("projects", &s1), "changed field must not match");
        assert!(!s0.same_stream("active", &s1), "changed field must not match");

        // 3. Measure view.delta with settled old_snap (HOT_PACKED empty) vs fresh Pending new_snap:
        //    compare against forced full diff of all 7 fields (old b28a1f1ee2 behavior where same_stream returned false).
        let iters = 30usize;
        let mut conn_new = crate::hub::Conn { local_view_socket: true, sent: vec![], client: 3, gen: "g".into(), view_id: "v".into(), target: json!({}), cbor: false, lastrev: 0 };

        let mut new_total = std::time::Duration::ZERO;
        let mut old_total = std::time::Duration::ZERO;
        let mut prev = make_snap(100, 0);
        for _ in 0..200 { if !prev.has_pending() { break; } tokio::time::sleep(std::time::Duration::from_millis(1)).await; }
        let _ = Hub::delta_reply(&mut conn_new, &json!({"requestRevision": 1, "viewDelta": {"version": 1, "token": ""}}), make_result(), Some(prev.clone()), false, 1, None, None, None, None, None);
        for k in 0..iters {
            let next_snap = make_snap(101 + k as u64, k + 1);
            // Measure old b28a1f1ee2 behavior: decompress all 7 settled old_snap fields + diff against new_snap.
            release_hot_packed();
            let t_old = std::time::Instant::now();
            for key in ["projects", "conversationHistory", "olderProjects", "bots", "active", "activeSettled", "sections"] {
                let a = prev.get(key).unwrap();
                let b = next_snap.get(key).unwrap();
                std::hint::black_box(crate::delta::diff(&a, &b));
            }
            old_total += t_old.elapsed();

            // Measure new behavior: view.delta with Pending digest same_stream (HOT_PACKED empty).
            release_hot_packed();
            let t_new = std::time::Instant::now();
            let out = Hub::delta_reply(
                &mut conn_new,
                &json!({"requestRevision": k + 2, "viewDelta": {"version": 1, "token": (k + 1).to_string()}}),
                make_result(),
                Some(next_snap.clone()),
                false, 1, None, None, None, None, None,
            );
            new_total += t_new.elapsed();
            assert!(out["viewDelta"]["ops"].is_array());
            for _ in 0..200 { if !next_snap.has_pending() { break; } tokio::time::sleep(std::time::Duration::from_millis(1)).await; }
            prev = next_snap;
        }
        let _ = prev;

        let old_ms = old_total.as_secs_f64() * 1e3 / iters as f64;
        let new_ms = new_total.as_secs_f64() * 1e3 / iters as f64;
        eprintln!(
            "PERF_VIEW_DELTA_PENDING (7 sidebar fields, 5 unchanged, settled old vs pending new): old_no_same_stream={old_ms:.3}ms -> digest_same_stream={new_ms:.3}ms ({:.2}x)",
            old_ms / new_ms.max(1e-6),
        );
    }

    #[tokio::test]
    async fn deferred_window_sublog_and_hydrate_rows_parity_and_bench() {
        // 1. Deferred window Arc<Value> parity + freeze/thaw + overlay key-change + benchmark
        let make_window = |rev: usize| -> Value {
            json!({
                "contextMessages": ["m0", "m1"],
                "messageIds": (0..49).map(|i| format!("m-{i:04}")).collect::<Vec<_>>(),
                "historyUnits": (0..49).map(|i| json!({"id": format!("u-{i:04}"), "kind": "msg", "len": 420 + i})).collect::<Vec<_>>(),
                "partial": [],
                "ids": (0..49).map(|i| format!("e-{i:04}")).collect::<Vec<_>>(),
                "anchor": {"id": format!("e-0048"), "offset": 0},
                "older": format!("cursor-older-{rev}"),
                "olderNext": format!("cursor-next-{rev}"),
                "hasMore": true,
                "remaining": 120 + rev,
                "newer": 0,
                "total": 169 + rev
            })
        };
        let win1 = Arc::new(make_window(1));
        let win2 = Arc::new(make_window(2));

        // Freeze/thaw preserves window Arc identity
        let pic = SentPicture {
            body: json!({"shown":{"text":"x".repeat(10_000)},"window":null}),
            snap: None, snap_bots_in_body: false, inv_id: 0,
            picker_agents: None, thread_entries: None, viewer_mech: None, project_page: None,
            window: Some(Arc::clone(&win1)),
        };
        let Some(Picture::Previous(arch)) = demote(Box::new(pic)) else { panic!("expected Previous") };
        let thawed = SentPicture::thaw(&arch).unwrap();
        assert!(Arc::ptr_eq(thawed.window.as_ref().unwrap(), &win1), "freeze/thaw must preserve window Arc");

        // Exact parity between inline window and deferred window across:
        // (a) initial whole body, (b) unchanged window, (c) changed window, (d) overlay open/close
        let mut c_inline = Conn { local_view_socket: true, sent: vec![], client: 1, gen: "g".into(), view_id: "v".into(), target: json!({}), cbor: false, lastrev: 0 };
        let mut c_defer = Conn { local_view_socket: true, sent: vec![], client: 2, gen: "g".into(), view_id: "v".into(), target: json!({}), cbor: false, lastrev: 0 };
        let steps: Vec<(u64, &str, Arc<Value>, Option<Value>)> = vec![
            (1, "", Arc::clone(&win1), None),
            (2, "1", Arc::clone(&win1), None),
            (3, "2", Arc::clone(&win2), None),
            (4, "3", Arc::clone(&win2), Some(json!({"kind": "palette"}))),
            (5, "4", Arc::clone(&win2), None),
        ];
        for (rev, base, w, ov) in &steps {
            let p = json!({"requestRevision": rev, "viewDelta": {"version": 1, "token": base}});
            let mut r_in = json!({"remoteReady": true, "shown": {"tick": rev}, "window": (**w).clone(), "session": {"sel": "t1"}});
            let mut r_def = json!({"remoteReady": true, "shown": {"tick": rev}, "window": null, "session": {"sel": "t1"}});
            if let Some(ov_v) = ov {
                r_in["overlay"] = ov_v.clone();
                r_def["overlay"] = ov_v.clone();
            }
            let out_in = Hub::delta_reply(&mut c_inline, &p, r_in, None, false, 0, None, None, None, None, None);
            let out_def = Hub::delta_reply(&mut c_defer, &p, r_def, None, false, 0, None, None, None, None, Some(Arc::clone(w)));
            assert_eq!(out_def, out_in, "deferred window delta must match inline byte-for-byte at step rev={rev}");
        }

        // Benchmark: steady-state unchanged window (500 iters)
        let iters_win = 500usize;
        let t_in = std::time::Instant::now();
        for k in 0..iters_win {
            let rev = (k + 10) as u64;
            let base = if k == 0 { "5".to_string() } else { (rev - 1).to_string() };
            let p = json!({"requestRevision": rev, "viewDelta": {"version": 1, "token": base}});
            let r = json!({"remoteReady": true, "shown": {"tick": rev}, "window": (*win2).clone(), "session": {"sel": "t1"}});
            std::hint::black_box(Hub::delta_reply(&mut c_inline, &p, r, None, false, 0, None, None, None, None, None));
        }
        let win_before_us = t_in.elapsed().as_secs_f64() * 1e6 / iters_win as f64;

        let t_def = std::time::Instant::now();
        for k in 0..iters_win {
            let rev = (k + 10) as u64;
            let base = if k == 0 { "5".to_string() } else { (rev - 1).to_string() };
            let p = json!({"requestRevision": rev, "viewDelta": {"version": 1, "token": base}});
            let r = json!({"remoteReady": true, "shown": {"tick": rev}, "window": null, "session": {"sel": "t1"}});
            std::hint::black_box(Hub::delta_reply(&mut c_defer, &p, r, None, false, 0, None, None, None, None, Some(Arc::clone(&win2))));
        }
        let win_after_us = t_def.elapsed().as_secs_f64() * 1e6 / iters_win as f64;

        // 2. SUB_LOG_CACHE zero-alloc Arc<Value> hit vs legacy format! + Value::clone + json!
        let sub_path = std::path::PathBuf::from("/home/user/.backplane/events.jsonl");
        let calls_val = Value::Array((0..24).map(|i| json!({
            "id": format!("sub-{i}"), "role": "research", "status": "done", "summary": format!("Inspected module {i} and verified callers")
        })).collect());
        let host_str = "desktop".to_string();
        let cached_full = Arc::new(json!({"host": &host_str, "calls": calls_val}));
        sub_log_cache_put(sub_path.clone(), "t-sub-bench".into(), 24, Arc::clone(&cached_full));
        let got_sub = sub_log_cache_get(&sub_path, "t-sub-bench", 24).unwrap();
        assert!(Arc::ptr_eq(&got_sub, &cached_full));

        let mut legacy_sub_map: std::collections::HashMap<String, (usize, Value)> = std::collections::HashMap::new();
        legacy_sub_map.insert(format!("{}|t-sub-bench", sub_path.display()), (24, calls_val.clone()));
        let iters_sub = 2000usize;
        let t_sub_old = std::time::Instant::now();
        for _ in 0..iters_sub {
            let key = format!("{}|t-sub-bench", sub_path.display());
            let v = legacy_sub_map.get(&key).filter(|(c, _)| *c == 24).map(|(_, v)| v.clone()).unwrap();
            std::hint::black_box(json!({"host": &host_str, "calls": v}));
        }
        let sub_before_us = t_sub_old.elapsed().as_secs_f64() * 1e6 / iters_sub as f64;

        let t_sub_new = std::time::Instant::now();
        for _ in 0..iters_sub {
            let v = sub_log_cache_get(&sub_path, "t-sub-bench", 24).unwrap();
            std::hint::black_box(v);
        }
        let sub_after_us = t_sub_new.elapsed().as_secs_f64() * 1e6 / iters_sub as f64;

        // 3. Model::hydrate_rows batched Store::cached_rows_batch (1 lock) vs 49 per-row cached_row locks
        let dir = crate::plat::tmp::dir("hydrate-rows-49-bench");
        let store = crate::store::Store::open(&dir.join("events.jsonl")).unwrap();
        let chunk = "Streaming assistant response line with tool output and verification details.\n".repeat(12);
        let mut lines = Vec::with_capacity(64);
        lines.push(json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/r","at":1}).to_string());
        lines.push(json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}).to_string());
        let mut ents = Vec::with_capacity(49);
        for i in 0..49u32 {
            let ev = json!({"$":"MessagePosted","thread":"t1","msg":format!("m-{i}"),"role":if i % 2 == 0 {"user"} else {"assistant"},"text":format!("Msg {i}: {chunk}"),"at":100 + i});
            lines.push(ev.to_string());
            ents.push(crate::model::Ent { seq: i + 3, ord: i + 1 });
        }
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        store.append_many(&refs).unwrap();
        // Warm the row cache with all 49 rows
        let rows_warm = crate::model::hydrate_rows(&store, &ents, true).unwrap();
        assert_eq!(rows_warm.len(), 49);

        // Compare 49 individual cached_row locks vs 1 batched cached_rows_batch lock
        let iters_hyd = 1000usize;
        let t_hyd_old = std::time::Instant::now();
        for _ in 0..iters_hyd {
            let mut out = Vec::with_capacity(ents.len());
            for &e in &ents {
                if let Some(c) = store.cached_row(e.seq, true) {
                    let mut r = (*c).clone();
                    r.ord = e.ord as u64;
                    out.push(r);
                }
            }
            std::hint::black_box(out);
        }
        let hyd_before_us = t_hyd_old.elapsed().as_secs_f64() * 1e6 / iters_hyd as f64;

        let t_hyd_new = std::time::Instant::now();
        for _ in 0..iters_hyd {
            let out = crate::model::hydrate_rows(&store, &ents, true).unwrap();
            std::hint::black_box(out);
        }
        let hyd_after_us = t_hyd_new.elapsed().as_secs_f64() * 1e6 / iters_hyd as f64;

        eprintln!(
            "PERF_WINDOW_SUBLOG_HYDRATE (49-row page):\n  delta_reply unchanged window: {win_before_us:.2}us -> {win_after_us:.2}us ({:.1}x)\n  SUB_LOG_CACHE hit:            {sub_before_us:.2}us -> {sub_after_us:.3}us ({:.1}x)\n  hydrate_rows (49 cached):     {hyd_before_us:.2}us -> {hyd_after_us:.2}us ({:.2}x)",
            win_before_us / win_after_us.max(0.001),
            sub_before_us / sub_after_us.max(0.001),
            hyd_before_us / hyd_after_us.max(0.001),
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
