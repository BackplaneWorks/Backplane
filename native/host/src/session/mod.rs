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
#[allow(dead_code)] pub mod composer; pub mod resend;
#[allow(dead_code)] pub mod dispatch;
#[allow(dead_code)] pub mod patch;
#[allow(dead_code)] pub mod select;
#[allow(dead_code)] pub mod slash;
pub mod thread_actions;
pub mod pages;
pub mod event_type;
pub use event_type::event_type;
#[cfg(test)] pub use actor::{take_reads, ViewActor};
pub use actor::{target_thread, begin_watch, finish_watch, forget, is_job, record_answer, record_answer_m, record_read, record_read_bound, record_reply, record_reply_bound, record_reply_bound_m, replied, replied_late};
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
            let skills = if position.is_object() && position["mentions"] != true {
                position["items"].take()
            } else if !slash::typing_at(&draft, caret) && composer::mention::skill_token_at(&draft, caret).is_some() {
                let tok = composer::mention::skill_token_at(&draft, caret).unwrap();
                let facts = crate::statehost::policies().and_then(|pol| {
                    pol.with_state(|st| composer::mention::skill_facts(st, &thread))
                });
                match facts {
                    Some(facts) => {
                        let idx = if crate::agents::skills::popup_index_cached(&facts.0) {
                            crate::agents::skills::popup_index(&facts.0)
                        } else {
                            let cwd = facts.0.clone();
                            tokio::task::spawn_blocking(move || crate::agents::skills::popup_index(&cwd))
                                .await
                                .unwrap_or_else(|_| Arc::new(vec![]))
                        };
                        Value::Array(composer::mention::skill_rows_from_index(&idx, &facts, tok))
                    }
                    None => Value::Array(vec![]),
                }
            } else {
                crate::statehost::policies().and_then(|pol| {
                    pol.with_state(|st| {
                        let claude = st.threads.get(&thread).is_none_or(|t| t.provider == "claude");
                        if slash::typing_at(&draft, caret) {
                            composer::slash_rows_at(claude, &draft, caret)
                        } else {
                            Value::Array(composer::mention::rows_at(st, &thread, &draft, caret))
                        }
                    })
                }).unwrap_or_else(|| Value::Array(vec![]))
            };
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
/// The newest bodies stay whatever they show: requests on their way may still name them.
const SENT_IN_FLIGHT: usize = 4;
/// Other places whose last body stays: a window holds four pictures (gpui delta.rs BASES), one of them the open one.
const SENT_OTHERS: usize = 3;

use crate::hub::{Picture, SentBody, SentPicture};

/// Immutable, `Arc`-shared payload produced by `Hub::enrich_shown` (`home`, `presence`, `fleet`,
/// optional `secondMachinePrompt`, and optional `memoryConflicts` / `memoryConflictUid`).
/// Carried as a sidecar on `SentPicture` while `body["shown"]` holds `Value::Null` placeholders,
/// so unchanged `view.update` ticks skip both deep cloning and deep diffing via `Arc::ptr_eq`.
pub struct EnrichPayload {
    pub home: Value,
    pub presence: Value,
    pub fleet: Value,
    pub second_machine_prompt: Option<Value>,
    pub conflicts: Option<(Value, Value)>,
    bytes: usize,
}

impl EnrichPayload {
    pub fn new(
        home: Value,
        presence: Value,
        fleet: Value,
        second_machine_prompt: Option<Value>,
        conflicts: Option<(Value, String)>,
    ) -> Self {
        let conflicts = conflicts.map(|(c, uid)| (c, Value::String(uid)));
        let mut bytes = 64
            + crate::hub::frame_bytes(&home)
            + crate::hub::frame_bytes(&presence)
            + crate::hub::frame_bytes(&fleet);
        if let Some(sm) = &second_machine_prompt {
            bytes += 24 + crate::hub::frame_bytes(sm);
        }
        if let Some((c, uid)) = &conflicts {
            bytes += 40 + crate::hub::frame_bytes(c) + crate::hub::frame_bytes(uid);
        }
        Self { home, presence, fleet, second_machine_prompt, conflicts, bytes }
    }

    #[inline]
    pub fn est_bytes(&self) -> usize {
        self.bytes
    }

    #[inline]
    pub fn get(&self, key: &str) -> Option<&Value> {
        match key {
            "home" => Some(&self.home),
            "presence" => Some(&self.presence),
            "fleet" => Some(&self.fleet),
            "secondMachinePrompt" => self.second_machine_prompt.as_ref(),
            "memoryConflicts" => self.conflicts.as_ref().map(|(c, _)| c),
            "memoryConflictUid" => self.conflicts.as_ref().map(|(_, u)| u),
            _ => None,
        }
    }

    pub fn place_placeholders(&self, o: &mut Map<String, Value>) {
        o.insert("home".into(), Value::Null);
        o.insert("presence".into(), Value::Null);
        o.insert("fleet".into(), Value::Null);
        if self.second_machine_prompt.is_some() {
            o.insert("secondMachinePrompt".into(), Value::Null);
        }
        if self.conflicts.is_some() {
            o.insert("memoryConflicts".into(), Value::Null);
            o.insert("memoryConflictUid".into(), Value::Null);
        }
    }

    pub fn hydrate_in_place(&self, o: &mut Map<String, Value>) {
        o.insert("home".into(), self.home.clone());
        o.insert("presence".into(), self.presence.clone());
        o.insert("fleet".into(), self.fleet.clone());
        if let Some(sm) = &self.second_machine_prompt {
            o.insert("secondMachinePrompt".into(), sm.clone());
        }
        if let Some((conflicts, uid)) = &self.conflicts {
            o.insert("memoryConflicts".into(), conflicts.clone());
            o.insert("memoryConflictUid".into(), uid.clone());
        }
    }
}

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
    project_page: Option<Arc<crate::present::screen::DeferredProjectPage>>,
    usage: Option<(u64, Arc<Value>)>,
    window: Option<Arc<Value>>,
    thread_parts: Option<crate::present::thread::DeferredThreadParts>,
    enrich: Option<Arc<EnrichPayload>>,
    room_posts: Option<crate::bots::DeferredRoomPosts>,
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

fn cached_arc_map_frame_bytes(id: u64, m: &Arc<Map<String, Value>>) -> usize {
    const CAP: usize = 32;
    static CACHE: std::sync::Mutex<([(usize, u64, usize); CAP], usize)> =
        std::sync::Mutex::new(([(0, 0, 0); CAP], 0));
    let ptr = Arc::as_ptr(m) as usize;
    {
        let g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&(_, _, bytes)) = g.0.iter().find(|&&(p, i, _)| p == ptr && i == id) {
            return bytes;
        }
    }
    let bytes: usize = 2 + m.iter().map(|(k, x)| k.len() + 3 + crate::hub::frame_bytes(x)).sum::<usize>();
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
            usage: self.usage,
            window: self.window,
            thread_parts: self.thread_parts,
            enrich: self.enrich,
            room_posts: self.room_posts,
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
            usage: old.usage.clone(),
            window: old.window.clone(),
            thread_parts: old.thread_parts.clone(),
            enrich: old.enrich.clone(),
            room_posts: old.room_posts.clone(),
        })
    }
}

fn demote(old: Box<SentPicture>) -> Option<Picture> {
    // Charge once, before scheduling. Count even shared payloads against
    // each token so a detached revision cannot silently pin a large tree.
    let (private, expanded) = crate::hub::frame_bytes_and_weight(&old.body);
    let bytes = private + 256
        + old.snap.as_ref().map_or(0, |s| s.bytes())
        + old.thread_entries.as_ref().map_or(0, |e| e.base.bytes() +
            e.tail.iter().map(|v| crate::json_budget::weight(v)).sum::<usize>())
        + old.picker_agents.as_ref().map_or(0, |(id, a)| cached_arc_frame_bytes(*id, a))
        + old.viewer_mech.as_ref().map_or(0, |m| cached_arc_frame_bytes(m.id, &m.value))
        + old.project_page.as_ref().map_or(0, |pp| cached_arc_frame_bytes(pp.base_id, &pp.base) + pp.est_bytes())
        + old.usage.as_ref().map_or(0, |(id, u)| cached_arc_frame_bytes(*id, u))
        + old.room_posts.as_ref().map_or(0, |rp| cached_arc_frame_bytes(rp.id, &rp.posts))
        + old.window.as_ref().map_or(0, |w| cached_arc_frame_bytes(Arc::as_ptr(w) as u64, w))
        + old.thread_parts.as_ref().and_then(|tp| tp.keys.as_ref()).map_or(0, |tk| cached_arc_map_frame_bytes(tk.id, &tk.map))
        + old.enrich.as_ref().map_or(0, |e| e.est_bytes());
    if bytes > COLD_BODY_BYTES {
        crate::present::screen::drop_off_thread(old);
        return None;
    }
    if private <= 24576 {
        // A short serialized object can still have many tiny nodes.
        let charge = bytes - private + expanded;
        if expanded <= 96 << 10 && charge <= COLD_BODY_BYTES {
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

/// Parts of `shown` that are only there on some pages. A difference can change a key but not add or remove one, so without
/// them every step between a page that has one and a page that has not was the whole picture.
const SOME_PAGES: [&str; 10] = ["projectPage", "search", "folders", "usage", "tokChip", "memory", "newSwarm", "tour", "setup", "migrate"];

/// The same keys in the same order on every page: a part that is not there is null, which the window reads like a missing one.
fn even_keys(shown: &mut Map<String, Value>) {
    for k in SOME_PAGES {
        let v = shown.shift_remove(k).unwrap_or(Value::Null);
        shown.insert(k.into(), v);
    }
}

fn target_key(target: &Value) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (target["kind"].as_str().unwrap_or(""), target["id"].as_str().unwrap_or("")).hash(&mut h);
    h.finish()
}

/// Which body goes when there are too many: the oldest one a window has no more use for (a newer body shows the same
/// place, or it is not one of the last places), else the oldest. So a busy thread's small updates do not push out the
/// one picture that makes the way back to another thread cheap.
fn spare_sent(sent: &[SentBody]) -> usize {
    let mut places = vec![sent[0].target];
    let mut spare = sent.len() - 1;
    let mut found = false;
    for (i, s) in sent.iter().enumerate().skip(1) {
        let last_of_place = !places.contains(&s.target);
        if last_of_place { places.push(s.target); }
        if i >= SENT_IN_FLIGHT && !(last_of_place && places.len() <= SENT_OTHERS + 1) { spare = i; found = true; }
    }
    if found { spare } else { sent.len() - 1 }
}

fn keep_sent(sent: &mut Vec<SentBody>, newest: SentBody, offered: &str) {
    use crate::present::screen::drop_off_thread;
    if let Some(i) = sent.iter().position(|s| s.token == newest.token) {
        drop_off_thread(sent.remove(i));
    }
    let alternating = sent.iter().skip(1).any(|s| s.token == offered);
    sent.insert(0, newest);
    let warm = if alternating && matches!(sent.get(1).map(|s| &s.picture), Some(Picture::Current(_))) { 2 } else { 1 };
    let mut i = warm;
    while i < sent.len() {
        if matches!(sent[i].picture, Picture::Current(_)) {
            let SentBody { token, target, picture: Picture::Current(old) } = sent.remove(i) else { unreachable!() };
            let Some(picture) = demote(old) else { continue };
            sent.insert(i, SentBody { token, target, picture });
        }
        i += 1;
    }
    let charge = |s: &SentBody| match &s.picture {
        Picture::Previous(data) => data.bytes,
        Picture::Shell(_, charge) => *charge,
        Picture::Current(_) => 0,
    };
    let mut bytes: usize = sent.iter().skip(warm).map(charge).sum();
    while sent.len() > warm && (sent.len() > SENT_KEEP || bytes > COLD_BODY_BYTES) {
        let gone = sent.remove(spare_sent(sent).max(warm));
        bytes -= charge(&gone);
        drop_off_thread(gone);
    }
    crate::present::screen::trim_when_idle();
}

#[test]
fn compact_bases_round_trip_and_hold_eight_targets() {
    assert!(std::mem::size_of::<SentBody>() <= 232);
    let body = json!({"shown":{"thread":{"entries":[{"id":"a","text":"🧩"}]}},"window":{"older":"cursor"}});
    let mut sent = Vec::new();
    for i in 1..=16 {
        let picture = SentPicture { body: body.clone(), snap: None, snap_bots_in_body: false,
            inv_id: 0, picker_agents: None, thread_entries: None, viewer_mech: None, project_page: None, usage: None, window: None, thread_parts: None, enrich: None, room_posts: None };
        keep_sent(&mut sent, SentBody { token: i.to_string(), target: 0, picture: Picture::Current(Box::new(picture)) }, "");
    }
    assert_eq!(sent.len(), SENT_KEEP);
    for item in sent.iter().skip(1) {
        let Picture::Shell(saved, bytes) = &item.picture else { panic!() };
        assert_eq!(saved.body, body);
        assert!(*bytes >= crate::json_budget::weight(&body));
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
        Hub::delta_reply(c, &p, result, None, false, 0, None, None, None, None, None, None, None, None, None)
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

#[test]
fn the_way_back_to_a_thread_is_small_after_many_updates_elsewhere() {
    let mut conn = Conn {
        local_view_socket: false, sent: Vec::new(), client: 0, gen: "1".into(),
        view_id: String::new(), target: Value::Null, cbor: true, lastrev: 0,
    };
    // Each place has 90 KB of its own, so about eleven bodies fit in the 1 MB.
    let reply = |c: &mut Conn, rev: u64, token: &str, id: &str, note: &str| {
        c.target = json!({"kind":"thread","id":id});
        let p = json!({"requestRevision":rev, "viewDelta":{"version":1,"token":token}});
        let result = json!({"remoteReady":true,"shown":{"text":id.repeat(45_000),"note":note},"window":{"older":"cursor"}});
        Hub::delta_reply(c, &p, result, None, false, 0, None, None, None, None, None, None, None, None, None)
    };
    reply(&mut conn, 1, "", "ta", "first");
    let mut rev = 2;
    reply(&mut conn, rev, "1", "tb", "0");
    for n in 1..=100 {
        let r = reply(&mut conn, rev + 1, &rev.to_string(), "tb", &n.to_string());
        assert_eq!(r["viewDelta"]["base"], rev.to_string());
        rev += 1;
        assert!(conn.sent.len() <= SENT_KEEP);
    }
    // Requests that were on their way when the last answers went out still find their body.
    assert!(conn.sent.len() >= 8 && conn.sent.iter().take(8).enumerate().all(|(i, s)| s.token == (rev - i as u64).to_string()));
    let back = reply(&mut conn, rev + 1, "1", "ta", "second");
    assert_eq!(back["viewDelta"]["base"], "1", "the hub still holds the picture the window offers");
    assert_eq!(back["viewDelta"]["ops"], json!([["s", ["shown", "note"], "second"]]));
    let bytes: usize = conn.sent.iter().map(|s| match &s.picture { Picture::Previous(d) => d.bytes, Picture::Shell(_, c) => *c, Picture::Current(_) => 0 }).sum();
    assert!(bytes <= COLD_BODY_BYTES);
}

#[test]
fn a_step_to_a_page_with_other_parts_is_a_difference() {
    let mut conn = Conn {
        local_view_socket: false, sent: Vec::new(), client: 0, gen: "1".into(),
        view_id: String::new(), target: Value::Null, cbor: true, lastrev: 0,
    };
    let reply = |c: &mut Conn, rev: u64, token: &str, shown: Value, usage: Option<Value>| {
        let p = json!({"requestRevision":rev, "viewDelta":{"version":1,"token":token}});
        let result = json!({"remoteReady":true,"shown":shown,"window":{"older":"cursor"}});
        Hub::delta_reply(c, &p, result, None, false, 0, None, None, None, None, usage.map(|u| (rev, Arc::new(u))), None, None, None, None)
    };
    let rows = "r".repeat(100_000);
    let whole = reply(&mut conn, 1, "", json!({"rows":rows,"fleet":null}), None);
    assert_eq!(whole["shown"]["rows"], rows);
    assert!(whole["shown"]["usage"].is_null() && whole["shown"]["projectPage"].is_null());
    // to a thread (its usage comes beside the body), to a project's page, and back to a page with neither
    let thread = reply(&mut conn, 2, "1", json!({"rows":rows,"fleet":null,"usage":null,"tokChip":"2k"}), Some(json!({"ctx":7})));
    assert_eq!(thread["viewDelta"]["base"], "1");
    assert_eq!(thread["viewDelta"]["ops"], json!([["s", ["shown", "usage"], {"ctx":7}], ["s", ["shown", "tokChip"], "2k"]]));
    let page = reply(&mut conn, 3, "2", json!({"rows":rows,"projectPage":{"key":"p"},"fleet":null,"usage":null,"tokChip":"2k"}), Some(json!({"ctx":7})));
    assert_eq!(page["viewDelta"]["ops"], json!([["s", ["shown", "projectPage"], {"key":"p"}]]));
    let plain = reply(&mut conn, 4, "3", json!({"rows":rows,"fleet":null}), None);
    assert_eq!(plain["viewDelta"]["ops"], json!([["s", ["shown", "projectPage"], null], ["s", ["shown", "usage"], null], ["s", ["shown", "tokChip"], null]]));
}

#[test]
fn only_the_last_places_keep_their_picture() {
    let body = |i: u64, target: u64| SentBody { token: i.to_string(), target, picture: Picture::Current(Box::new(SentPicture {
        body: json!({"shown":{"i":i}}), snap: None, snap_bots_in_body: false, inv_id: 0, picker_agents: None, thread_entries: None,
        viewer_mech: None, project_page: None, usage: None, window: None, thread_parts: None, enrich: None, room_posts: None })) };
    let mut sent = Vec::new();
    for i in 1..=6 { keep_sent(&mut sent, body(i, i), ""); }
    for i in 7..=60 { keep_sent(&mut sent, body(i, 6), ""); }
    assert_eq!(sent.len(), SENT_KEEP);
    let others: Vec<u64> = sent.iter().map(|s| s.target).filter(|t| *t != 6).collect();
    assert_eq!(others, [5, 4, 3]);
}

#[test]
fn deferred_enrich_delta_reply_and_freeze_thaw_round_trip() {
    let e1 = Arc::new(EnrichPayload::new(
        json!({"here": "box1", "linked": [{"id": "p1", "online": true}]}),
        json!({"away": false, "home": "box1"}),
        json!({"label_key": "fleet.ok"}),
        None,
        None,
    ));
    let e2 = Arc::new(EnrichPayload::new(
        json!({"here": "box1", "linked": [{"id": "p1", "online": false}]}),
        json!({"away": true, "home": "box1"}),
        json!({"label_key": "fleet.ok"}),
        Some(json!({"bot": "Alex", "link": "p1"})),
        Some((json!([{"id": "c1"}]), "uber".into())),
    ));

    let make_res = |text: &str, en: &EnrichPayload| -> Value {
        let mut sm = Map::new();
        sm.insert("text".into(), json!(text));
        en.place_placeholders(&mut sm);
        json!({"remoteReady": true, "shown": Value::Object(sm), "window": {"older": "cursor"}})
    };

    let mut conn = Conn {
        local_view_socket: false, sent: Vec::new(), client: 0, gen: "1".into(),
        view_id: String::new(), target: Value::Null, cbor: true, lastrev: 0,
    };

    // 1. Non-delta full reply must hydrate enrich fields in place.
    let full = Hub::delta_reply(
        &mut conn,
        &json!({"requestRevision": 1}),
        make_res("v0", &e2),
        None, false, 0, None, None, None, None, None, None, None,
        Some(Arc::clone(&e2)),
        None,
    );
    assert_eq!(full["shown"]["home"], e2.home);
    assert_eq!(full["shown"]["presence"], e2.presence);
    assert_eq!(full["shown"]["fleet"], e2.fleet);
    assert_eq!(full["shown"]["secondMachinePrompt"], e2.second_machine_prompt.as_ref().unwrap().clone());
    assert_eq!(full["shown"]["memoryConflicts"], e2.conflicts.as_ref().unwrap().0);
    assert_eq!(full["shown"]["memoryConflictUid"], e2.conflicts.as_ref().unwrap().1);

    // 2. Initial delta reply (unknown/empty base): hydrates full body and records SentPicture with enrich.
    let r1 = Hub::delta_reply(
        &mut conn,
        &json!({"requestRevision": 1, "viewDelta": {"version": 1, "token": ""}}),
        make_res("v1", &e1),
        None, false, 0, None, None, None, None, None, None, None,
        Some(Arc::clone(&e1)),
        None,
    );
    assert_eq!(r1["shown"]["home"], e1.home);
    assert_eq!(r1["shown"]["presence"], e1.presence);
    assert_eq!(r1["viewDelta"]["token"], "1");

    // 3. Unchanged enrich (same Arc) + changed text: emits ONLY text op, zero enrich ops.
    let r2 = Hub::delta_reply(
        &mut conn,
        &json!({"requestRevision": 2, "viewDelta": {"version": 1, "token": "1"}}),
        make_res("v2", &e1),
        None, false, 0, None, None, None, None, None, None, None,
        Some(Arc::clone(&e1)),
        None,
    );
    assert_eq!(r2["viewDelta"]["base"], "1");
    assert_eq!(r2["viewDelta"]["ops"], json!([["s", ["shown", "text"], "v2"]]));

    // 4. Freeze -> thaw round-trip preserves `enrich` sidecar.
    let pic = SentPicture {
        body: json!({"shown": {"text": "v2", "home": null, "presence": null, "fleet": null}}),
        snap: None, snap_bots_in_body: false, inv_id: 0, picker_agents: None,
        thread_entries: None, viewer_mech: None, project_page: None, usage: None,
        window: None, thread_parts: None, enrich: Some(Arc::clone(&e1)), room_posts: None,
    };
    let frozen = pic.freeze().expect("freeze");
    let archive = Archive {
        bytes: 1024,
        frozen: Arc::new(std::sync::LazyLock::new(Box::new(move || Some(frozen)))),
    };
    let thawed = SentPicture::thaw(&archive).expect("thaw");
    assert!(Arc::ptr_eq(thawed.enrich.as_ref().unwrap(), &e1));

    // 5. Enrich changed + optional keys added: delta updates shown cleanly.
    let r3 = Hub::delta_reply(
        &mut conn,
        &json!({"requestRevision": 3, "viewDelta": {"version": 1, "token": "2"}}),
        make_res("v2", &e2),
        None, false, 0, None, None, None, None, None, None, None,
        Some(Arc::clone(&e2)),
        None,
    );
    assert_eq!(r3["viewDelta"]["base"], "2");
    let ops_str = serde_json::to_string(&r3["viewDelta"]["ops"]).unwrap();
    assert!(ops_str.contains("secondMachinePrompt"));
    assert!(ops_str.contains("memoryConflicts"));
    assert!(ops_str.contains("memoryConflictUid"));
}

#[test]
fn frame_bytes_and_weight_matches_two_pass_and_is_faster() {
    let sample = json!({
        "shown": {
            "thread": {
                "id": "h|t1",
                "title": "Bench thread",
                "entries": (0..32).map(|i| json!({"id": format!("m{i}"), "kind": "assistant", "text": "hello world ".repeat(12), "blocks": [{"tag": "p", "kids": [{"text": "body"}]}]})).collect::<Vec<_>>(),
                "commands": crate::session::composer::words(),
            }
        },
        "session": {"sel": "t1", "drafts": {"t1": "draft text"}, "info": {"a": "1", "b": "2"}}
    });
    let (fb, wt) = crate::hub::frame_bytes_and_weight(&sample);
    assert_eq!(fb, crate::hub::frame_bytes(&sample));
    assert_eq!(wt, crate::json_budget::weight(&sample));
    let iters = 500usize;
    let t0 = std::time::Instant::now();
    for _ in 0..iters {
        std::hint::black_box((crate::hub::frame_bytes(&sample), crate::json_budget::weight(&sample)));
    }
    let two_pass_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;
    let t1 = std::time::Instant::now();
    for _ in 0..iters {
        std::hint::black_box(crate::hub::frame_bytes_and_weight(&sample));
    }
    let one_pass_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;
    eprintln!("BENCH demote.measure: two_pass={two_pass_us:.1}us one_pass={one_pass_us:.1}us speedup={:.2}x", two_pass_us / one_pass_us.max(0.001));
}

#[test]
fn sub_log_cache_lru_promotes_hits_and_retains_32_rows() {
    let cache = SubLogCache::default(); // its own: other tests put entries into SUB_LOG_CACHE meanwhile
    let tmp = crate::plat::tmp::dir("sublog-lru-unique");
    let store = tmp.to_path_buf();
    // Insert 80 threads (> old cap 64)
    for i in 0..80usize {
        let th = format!("lru-th-{i:03}");
        let val = Arc::new(json!({"host": "h", "calls": {"i": i}}));
        let rows = Arc::new(vec![(i as u32 + 1, None)]);
        sub_log_cache_put(&cache, store.clone(), th, i + 1, val, rows);
        // Touch thread 0 before it falls past the 32-entry rows retention window so true LRU keeps it hot
        if i == 25 || i == 50 || i == 75 {
            assert!(sub_log_cache_get(&cache, &store, "lru-th-000", 1).is_some());
        }
    }
    // Thread 0 must still be present in the 256-entry LRU AND still retain its rows!
    assert!(sub_log_cache_get(&cache, &store, "lru-th-000", 1).is_some(), "LRU-promoted thread must survive >64 inserts");
    assert!(sub_log_cache_prev_rows(&cache, &store, "lru-th-000").is_some(), "LRU-promoted thread must retain rows");
    // Most recent 32 threads must retain rows; oldest threads must have dropped rows to bound RAM.
    let mut retained = 0usize;
    for i in 0..80usize {
        if sub_log_cache_prev_rows(&cache, &store, &format!("lru-th-{i:03}")).is_some() {
            retained += 1;
        }
    }
    assert_eq!(retained, SUB_LOG_ROWS_RETAIN, "must retain rows for exactly SUB_LOG_ROWS_RETAIN threads");
}

#[tokio::test]
async fn window_for_bot_chat_batches_older_page_in_single_get_many() {
    use crate::{hub::Cfg, presenter::Canned};
    let home = crate::plat::tmp::dir("window-for-bot-batch");
    let hub = Hub::start(
        Cfg { home: home.to_path_buf(), version: "0.17.4-dev".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
        Arc::new(Canned { reply: json!({}) }),
    ).await.unwrap();
    let now = 1_750_000_000u64;
    let mut evs = vec![
        json!({"$":"ThreadCreated","id":"bot-th","project":"","title":"Bot Chat","env":"local","branch":"","worktree":"","provider":"claude","model":"opus","at":now}),
    ];
    for i in 0..64u64 {
        evs.push(json!({"$":"MessagePosted","thread":"bot-th","msg":format!("m{i:03}"),"role":if i % 2 == 0 { "user" } else { "assistant" },"text":format!("msg {i}"),"at":now + i}));
    }
    // Also seed 600 subagent log entries to benchmark cold vs LRU-cached `sub_log_for`
    let sub_key = crate::agents::bg::log("bot-th");
    for i in 0..600u64 {
        evs.push(json!({"$":"ActivityLogged","thread":sub_key,"act":format!("a{i:04}"),"tone":"info","kind":"Read","summary":format!("file_{i}.rs"),"role":"call-1","at":now + i}));
    }
    hub.commit_many(&evs).await.unwrap();

    // Measure `get_many_calls` delta on a cold `window_for` (must batch page + older_p into <=1 call)
    let before_calls = hub.store.get_many_calls();
    let req = json!({"target": {"kind": "thread", "id": "bot-th"}});
    let out = hub.window_for(&req, 0, Some("bot-th")).await.expect("window_for");
    let after_calls = hub.store.get_many_calls();
    // Cold `window_for` overlaps `hydrate_sub_log` concurrently (1 get_many for page+older_p, 1 for cold sub_log)
    assert!(after_calls - before_calls <= 2, "window_for + cold sub_log must make <=2 store.get_many calls, got {}", after_calls - before_calls);
    assert!(!out.bb);

    // Warm `sub_log_for` LRU hit must make 0 store.get_many calls
    let t_cold = std::time::Instant::now();
    let snap = { hub.model().await.tail_ents_snap(&sub_key, crate::present::panels::SUB_WINDOW) };
    let _ = hub.hydrate_sub_log("bot-th-cold".into(), 600, snap).await;
    let cold_us = t_cold.elapsed().as_secs_f64() * 1e6;

    let calls_before_warm = hub.store.get_many_calls();
    let iters = 200usize;
    let t_warm = std::time::Instant::now();
    for _ in 0..iters {
        std::hint::black_box(hub.sub_log_for("bot-th").await);
    }
    let warm_us = t_warm.elapsed().as_secs_f64() * 1e6 / iters as f64;
    assert_eq!(hub.store.get_many_calls(), calls_before_warm, "warm sub_log_for LRU hit must make 0 store.get_many calls");
    eprintln!(
        "BENCH Target #2 sub_log_for (600 entries, {iters} iters): cold={cold_us:.1}us lru_hit={warm_us:.1}us speedup={:.1}x",
        cold_us / warm_us.max(0.01)
    );
    let _ = std::fs::remove_dir_all(&home);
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

#[cfg(any(all(target_os = "linux", target_env = "gnu", not(test)), all(test, feature = "memory-bench", target_os = "linux")))]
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
    let idx = g.iter().rposition(|e| key.matches(&e.key))?;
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
    let idx = g.iter().rposition(|(k, _)| key.matches(k))?;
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
    "subLog", "subView", "liveText", "liveParas", "incoming", "compacting", "memory", "noOverlay",
];

#[cfg(test)]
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
/// (Hub::error has retryable:false for every code). `kind` says this hub keeps the two apart: a thread that is gone is STALE_VIEW, never this.
/// A refused typed field's name for the log (` field "title"`), never its text: which box the window types into that nothing takes.
fn field_of(params: &Value) -> String { if params["action"] != "bfield" { return String::new() } params["value"].as_str().and_then(|v| v.split_once('\u{1f}')).map(|(n, _)| format!(" field {:?}", n.chars().take(60).collect::<String>())).unwrap_or_default() }
fn unavailable(id: &Value) -> Value { json!({"t":"reply","id":id,"ok":false,"error":{"code":"PRESENTER_UNAVAILABLE","retryable":true,"kind":"later","compatibilityRequired":false}}) }

/// The error a policy reply stands for: `refused` (page action not offered / token not held) is INVALID_REQUEST, `stale` (the target does not exist) STALE_VIEW.
fn policy_error(pol: &Value) -> Option<&'static str> {
    if pol.get("refused") == Some(&json!(true)) { Some("INVALID_REQUEST") } else if pol.get("stale") == Some(&json!(true)) { Some("STALE_VIEW") } else { None }
}

/// Hub.autosettle.read_view: only a rendered `view.open` of a thread that is not a mirror marks its newest reply read (view.update polls,
/// view.page history pages and every other request do not).
fn acknowledges(method: &str, mirror: bool) -> bool { method == "view.open" && !mirror }

type SubLogRow = (String, String, String, u64);
type SubLogCachedRow = (u32, Option<Arc<SubLogRow>>);
struct SubLogCacheEntry {
    store_path: std::path::PathBuf,
    thread: String,
    count: usize,
    value: Arc<Value>,
    /// Hydrated `(seq, Option<Arc<(role, akind, text, at)>>)` for the newest `SUB_WINDOW` entries,
    /// kept for the most-recent active threads so incremental subagent log growth only hydrates
    /// the newly-appended `delta` entries from disk with zero String clones on reused rows.
    rows: Option<Arc<Vec<SubLogCachedRow>>>,
}
const SUB_LOG_CACHE_CAP: usize = 256;
const SUB_LOG_ROWS_RETAIN: usize = 32;
type SubLogCache = std::sync::Mutex<Vec<SubLogCacheEntry>>;
static SUB_LOG_CACHE: SubLogCache = SubLogCache::new(Vec::new());
static SUB_LOG_HOST: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();

fn sub_log_cache_trim_rows(g: &mut [SubLogCacheEntry]) {
    let drop_before = g.len().saturating_sub(SUB_LOG_ROWS_RETAIN);
    for e in &mut g[..drop_before] {
        e.rows = None;
    }
}

fn sub_log_cache_get(cache: &SubLogCache, store_path: &std::path::Path, thread: &str, count: usize) -> Option<Arc<Value>> {
    let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
    let pos = g
        .iter()
        .position(|e| e.count == count && e.thread == thread && e.store_path.as_path() == store_path)?;
    // Promote hit to MRU (back of Vec) so active threads are never evicted by FIFO churn.
    let last = g.len() - 1;
    if pos != last {
        let entry = g.remove(pos);
        g.push(entry);
        sub_log_cache_trim_rows(&mut g);
    }
    Some(Arc::clone(&g.last().unwrap().value))
}

fn sub_log_cache_prev_rows(cache: &SubLogCache, store_path: &std::path::Path, thread: &str) -> Option<Arc<Vec<SubLogCachedRow>>> {
    let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
    let pos = g
        .iter()
        .position(|e| e.thread == thread && e.store_path.as_path() == store_path)?;
    let rows = g[pos].rows.as_ref().map(Arc::clone);
    if rows.is_some() {
        let last = g.len() - 1;
        if pos != last {
            let entry = g.remove(pos);
            g.push(entry);
            sub_log_cache_trim_rows(&mut g);
        }
    }
    rows
}

fn sub_log_cache_put(
    cache: &SubLogCache,
    store_path: std::path::PathBuf,
    thread: String,
    count: usize,
    value: Arc<Value>,
    rows: Arc<Vec<SubLogCachedRow>>,
) {
    let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = g.iter().position(|e| e.thread == thread && e.store_path == store_path) {
        g.remove(pos);
    }
    if g.len() >= SUB_LOG_CACHE_CAP {
        g.remove(0);
    }
    g.push(SubLogCacheEntry { store_path, thread, count, value, rows: Some(rows) });
    // Keep hydrated raw rows only for the newest `SUB_LOG_ROWS_RETAIN` MRU threads to bound RAM.
    sub_log_cache_trim_rows(&mut g);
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
        // the code this draw runs, were it dropped from memory, is read back now and not a fault at a time under the state's lock
        #[cfg(target_os = "linux")] let _pages = crate::progpages::draw();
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
                let (th, pg) = { prof!("view.bot_page"); Box::pin(crate::bots::bot_view_from(&me, id, &tab, now_ms() / 1000, from)).await };
                (th.map(|t| (id.to_string(), t)), pg)
            }
            _ => (None, None),
        };
        actor::set_bot(c.client, bot.clone());
        if let (Some(_), Some(pg), Some(o)) = (&bot, bot_page, params.as_object_mut()) {
            o.insert("botPage".into(), pg);
        }
        let mut presented_room_posts: Option<crate::bots::DeferredRoomPosts> = None;
        if let (("room", id), Some(o)) = ((p["target"]["kind"].as_str().unwrap_or(""), p["target"]["id"].as_str().unwrap_or("")), params.as_object_mut()) {
            let me = self.arc();
            if let Some((pg, rp)) = { prof!("view.room_page"); Box::pin(crate::bots::room_page_deferred(&me, id, now_ms() / 1000)).await } {
                o.insert("roomPage".into(), pg);
                presented_room_posts = rp;
            }
        }
        let before = actor::page(c.client, &view_id, m, p["action"].as_str().unwrap_or(""), &p["target"], if m == "view.page" { page_before(p) } else { 0 });
        // the conversation the target shows: a thread's own, a bot's chat thread (a bot view without its window stays on "Updating conversation...")
        // and a swarm's page the thread its viewer is drawn for (present::swarmform::viewer_thread): drawn under the page, the viewer beside it
        let shown: Option<String> = match p["target"]["kind"].as_str() { Some("thread") => p["target"]["id"].as_str().map(str::to_string), Some("bot") => bot.as_ref().map(|(_, t)| t.clone()),
            Some("room") => Some(crate::present::swarmform::viewer_thread(&params["roomPage"])).filter(|t| !t.is_empty()), _ => None };
        // infinite context (bots/recall/progress.rs): how far the shown thread's memory is written, for its context chip
        if let (Some(th), Some(o)) = (shown.as_deref(), params.as_object_mut()) { if let Some(m) = crate::bots::recall::progress::shown(&self.cfg.home, th) { o.insert("memory".into(), m); } }
        // the finished paragraphs of the reply being written (paras.rs), for a view that asks, over the newest page of the thread's own timeline
        let paras_of = shown.as_deref().filter(|_| p["paragraphs"] == json!(1) && before == 0 && p["session"]["sub"].as_str().unwrap_or("").is_empty());
        self.paras.watch(c.client, paras_of);
        let mut paras = paras_of.map(|t| self.paras.shown(t)).unwrap_or_default();
        let mut out = { prof!("view.window_for"); self.window_for(p, before, shown.as_deref()).await };
        // read before the page and after it: one gone meanwhile became a message, and the page is read again to have it
        for _ in 0..3 {
            let Some(t) = paras_of.filter(|_| !paras.is_empty()) else { break };
            let had = std::mem::replace(&mut paras, self.paras.shown(t));
            if had.iter().all(|(id, _)| paras.iter().any(|(x, _)| x == id)) { break }
            out = self.window_for(p, before, shown.as_deref()).await;
        }
        let (window, page_json_arc, sub_log_ready) = match out {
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
        // its agent compacts the conversation: the Working row's word
        if let (Some(th), true, Some(o)) = (shown.as_deref(), has_page, params.as_object_mut()) { if self.is_compacting(th) { o.insert("compacting".into(), json!(true)); } }
        if let (true, Some(o)) = (has_page && !paras.is_empty(), params.as_object_mut()) { o.insert("liveParas".into(), paras.iter().map(|(id, text)| json!({"id": id, "text": text})).collect()); }
        // the thread's subagent log, for the Subagents panel's rows and their drill-down (present/panels.rs `subs_at`)
        let has_sub_log = sub_log_ready.is_some();
        let cached_sub_log_for_presenter: Option<std::sync::Arc<Value>> = if let (Some(_th), true) = (shown.as_deref(), has_page) {
            let log_arc: Option<std::sync::Arc<Value>> = match sub_log_ready {
                Some(SubLogSnap::Ready(v)) => Some(v),
                Some(SubLogSnap::Hydrate { thread, count, snap }) => Some(self.hydrate_sub_log(thread, count, snap).await),
                None => None,
            };
            if self.presenter.wants_log() {
                let log = log_arc.as_deref().cloned().unwrap_or(Value::Null);
                if let Some(o) = params.as_object_mut() { o.insert("subLog".into(), log); }
                None
            } else {
                // Bind `subLog` zero-copy via `CachedSubLogGuard` on the presenter thread: zero deep clone
                // on every `rpc.view.update`.
                log_arc
            }
        } else {
            None
        };
        // the subagent this window has open over the thread (its session's `sub`: the call that started it), its own timeline in place of the thread's
        if let (Some(th), true) = (shown.as_deref(), has_page) { if let Some(k) = p["session"]["sub"].as_str().filter(|k| !k.is_empty() && k.len() <= 256) {
            let v = if has_sub_log { self.sub_view_for(th, k).await } else { Value::Null };
            if let Some(o) = params.as_object_mut() { o.insert("subView".into(), v); } } }
        if let (Some(o), true) = (params.as_object_mut(), p.get("session").map_or(false, Value::is_object)) { o.insert("session".into(), actor::input(c.client, &view_id, p)); }
        { let reads = actor::take_reads(c.client, &view_id, &p["target"]); if let Some(o) = params.as_object_mut() { o.remove("reads"); if !reads.is_empty() { o.insert("reads".into(), Value::Array(reads)); } } }   // only the hub says what it read
        // Hub.autosettle.read_view: mark the opened thread read before building the view so the reply itself reflects the read state immediately.
        // Its write follows and nobody waits for it (`Policy::read_now`): `rev` is the log's without it, and the window hears of it as of any other line.
        if m == "view.open" {
            let th = match p["target"]["kind"].as_str() { Some("thread") => p["target"]["id"].as_str().map(str::to_string), Some("bot") => bot.as_ref().map(|(_, t)| t.clone()), _ => None };
            if let (Some(th_id), Some(pol)) = (th.as_deref().filter(|t| !t.is_empty()), crate::statehost::policies()) {
                let _ = composer::mention::try_refs(|| {
                    if let Some(cwd) = pol.with_state(|st| composer::mention::thread_skill_facts(st, th_id).0).filter(|c| !c.is_empty()) {
                        crate::agents::skills::warm_popup_index(cwd);
                    }
                });
            }
            if let (Some(th), Some(pol)) = (th.filter(|t| !t.is_empty() && acknowledges(m, self.far().map_or(false, |f| f.has(t)))), crate::statehost::policy_for(self)) {
                pol.read_now(&th, now_ms() / 1000, |evs| self.commit_later(evs));
            }
        }
        actor::set_local(&mut params, actor::local_in(c.client, &view_id, m, &p["target"]));
        // the picture is built on the blocking pool: the Rust screens are synchronous (tens of ms of sidebar for a big home, and a wait on the policies'
        // lock while a commit holds it), and on a runtime worker they held up every other connection's reads and writes scheduled there
        let presented = { let pr = self.presenter.clone(); let rt = tokio::runtime::Handle::current();
            match tokio::task::spawn_blocking(prof_carry!(move || {
                let _page_guard = crate::present::thread::CachedPageGuard::set_source(cached_page_for_presenter);
                let _sub_log_guard = crate::present::thread::CachedSubLogGuard::set(cached_sub_log_for_presenter);
                let thread_parts_guard = crate::present::thread::DeferredThreadGuard::enter();
                let mut originals = crate::retained::Originals::default();
                let res = originals.run(|| { prof!("present.view"); rt.block_on(pr.view_presented(&params)) });
                let thread_parts = thread_parts_guard.take();
                drop(_sub_log_guard);
                drop(_page_guard);
                // Drop `params` (which holds `session` + `subLog`) off the RPC critical path.
                #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
                let pending = crate::memory_bench::Pending::new();
                rt.spawn_blocking(move || {
                    drop(params);
                    #[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
                    drop(pending);
                });
                res.map(|presented| (presented, originals, thread_parts))
            })).await { Ok(r) => r, Err(e) => Err(anyhow::anyhow!("presenter task: {e}")) } };
        let (presented, mut originals, presented_thread_parts) = match presented {
            Ok(v) => v,
            Err(e) => {
                let err_kind = p["target"]["kind"].as_str().unwrap_or("?");
                let err_action = p["action"].as_str().unwrap_or("");
                let err_field = field_of(p);
                eprintln!("view unavailable: target {err_kind} action {err_action:?}{err_field}: {e:#}");
                // (a window asks again every few seconds: said once in 30 s)
                static SAID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                let (th, now) = (p["target"]["id"].as_str().unwrap_or(""), crate::hub::now_ms());
                if err_kind == "thread" && th.contains('~') && now.saturating_sub(SAID.load(std::sync::atomic::Ordering::Relaxed)) >= 30_000 {
                    SAID.store(now, std::sync::atomic::Ordering::Relaxed);
                    if let Some(line) = self.mirrors().lacks(th, self.far().is_some_and(|f| f.has(th))) { eprintln!("{line}"); }
                }
                return vec![unavailable(&id)];
            }
        }; // (content-free: kind, action and the presenter's reason)
        let (mut pol, presented_snap, snap_bots_in_body, presented_picker_agents, presented_thread_entries, presented_viewer_mech, presented_project_page, presented_usage) = (presented.value, presented.snap, presented.snap_bots_in_body, presented.picker_agents, presented.thread_entries, presented.viewer_mech, presented.project_page, presented.usage);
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
        let presented_enrich = if let Some(o) = result.get_mut("shown").and_then(Value::as_object_mut) {
            Some(Box::pin(self.enrich_shown_deferred(o, presented_snap.as_deref())).await)
        } else {
            None
        };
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
        let result = originals.run(|| Self::delta_reply(c, p, result, presented_snap, snap_bots_in_body, inv_id, presented_picker_agents, presented_thread_entries, presented_viewer_mech, presented_project_page, presented_usage, presented_window, presented_thread_parts, presented_enrich, presented_room_posts));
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

    pub(crate) async fn enrich_shown_deferred(&self, o: &mut Map<String, Value>, snap: Option<&crate::present::screen::SnapFields>) -> Arc<EnrichPayload> {
        prof!("view.enrich");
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
            hit.place_placeholders(o);
            return hit;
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
        let payload = Arc::new(EnrichPayload::new(
            home_val,
            presence_val,
            fleet_val,
            second_machine_prompt,
            conflicts_val,
        ));
        if cacheable {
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
                payload: Arc::clone(&payload),
            });
        }
        payload.place_placeholders(o);
        payload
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
            match sub_log_cache_get(&SUB_LOG_CACHE, self.store.path(), thread, n) {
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
        prof!("view.sub_log");
        let store = self.store.clone();
        let prev_rows = sub_log_cache_prev_rows(&SUB_LOG_CACHE, self.store.path(), &thread);
        let (v, next_rows) = tokio::task::spawn_blocking(prof_carry!(move || {
            let ents = snap.resolve();
            let cached_rows: Vec<SubLogCachedRow> = if let Some(prev) = prev_rows {
                // Fast path: append-only log growth shifts the newest-first window by `delta` entries.
                let prefix_delta = prev.first().and_then(|(first_seq, _)| {
                    let delta = ents.iter().position(|e| e.seq == *first_seq)?;
                    let overlap = ents.len() - delta;
                    (overlap <= prev.len()
                        && ents[delta..].iter().zip(prev[..overlap].iter()).all(|(e, (s, _))| e.seq == *s))
                        .then_some(delta)
                });
                if let Some(delta) = prefix_delta {
                    let missing = &ents[..delta];
                    let hydrated_missing: std::collections::HashMap<u32, Arc<SubLogRow>> = if missing.is_empty() {
                        std::collections::HashMap::new()
                    } else {
                        crate::model::Model::hydrate_tail(&store, missing)
                            .into_iter()
                            .map(|r| (r.seq as u32, Arc::new((r.role, r.akind, r.text, r.at))))
                            .collect()
                    };
                    let mut out: Vec<SubLogCachedRow> = Vec::with_capacity(ents.len());
                    for e in missing {
                        out.push((e.seq, hydrated_missing.get(&e.seq).map(Arc::clone)));
                    }
                    let overlap = ents.len() - delta;
                    out.extend(prev[..overlap].iter().map(|(s, r)| (*s, r.as_ref().map(Arc::clone))));
                    out
                } else {
                    let prev_map: std::collections::HashMap<u32, usize> =
                        prev.iter().enumerate().map(|(idx, (seq, _))| (*seq, idx)).collect();
                    let missing: Vec<crate::model::Ent> = ents
                        .iter()
                        .copied()
                        .filter(|e| !prev_map.contains_key(&e.seq))
                        .collect();
                    let hydrated_missing: std::collections::HashMap<u32, Arc<SubLogRow>> = if missing.is_empty() {
                        std::collections::HashMap::new()
                    } else {
                        crate::model::Model::hydrate_tail(&store, &missing)
                            .into_iter()
                            .map(|r| (r.seq as u32, Arc::new((r.role, r.akind, r.text, r.at))))
                            .collect()
                    };
                    ents.iter()
                        .map(|e| {
                            let row = if let Some(&idx) = prev_map.get(&e.seq) {
                                prev[idx].1.as_ref().map(Arc::clone)
                            } else {
                                hydrated_missing.get(&e.seq).map(Arc::clone)
                            };
                            (e.seq, row)
                        })
                        .collect()
                }
            } else {
                let hydrated = crate::model::Model::hydrate_tail(&store, &ents);
                let mut by_seq: std::collections::HashMap<u32, Arc<SubLogRow>> = hydrated
                    .into_iter()
                    .map(|r| (r.seq as u32, Arc::new((r.role, r.akind, r.text, r.at))))
                    .collect();
                ents.iter().map(|e| (e.seq, by_seq.remove(&e.seq))).collect()
            };
            let v = crate::present::panels::sub_log_iter(
                cached_rows
                    .iter()
                    .filter_map(|(_, r)| r.as_deref())
                    .map(|(c, k, t, a)| (c.as_str(), k.as_str(), t.as_str(), *a)),
            );
            (v, Arc::new(cached_rows))
        })).await.unwrap_or_else(|_| (Value::Null, Arc::new(Vec::new())));
        let host = SUB_LOG_HOST.get_or_init(|| async { crate::net::botnet::name().await }).await;
        let full = Arc::new(json!({"host": host, "calls": v}));
        sub_log_cache_put(&SUB_LOG_CACHE, self.store.path().to_path_buf(), thread, n, Arc::clone(&full), next_rows);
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
        let Some(from) = page.rows.iter().min_by_key(|r| r.ord).map(|r| crate::model::Ent { seq: r.seq as u32, ord: r.ord as u32 }) else { return false };
        let turn = match far {
            Some(f) => crate::present::thread::turn_of(&crate::present::thread::back_to_input(thread, from, |e| f.page(thread, e.ord as u64, 32).map(|p| p.rows).unwrap_or_default())),
            None => crate::data::bot_turn_before(self, thread, (from.seq as usize).saturating_sub(1)).await,
        };
        crate::present::thread::backend_at(turn, thread, &page.rows)
    }
    /// The page a desktop is given before `before`, and whether it begins in a backend turn
    #[cfg(test)]
    pub(crate) async fn bot_page(&self, thread: &str, before: u64) -> Option<(Arc<Value>, bool)> {
        self.window_for(&json!({"target":{"kind":"thread","id":thread}}), before, Some(thread)).await.map(|w| (w.page_source.load(), w.bb))
    }
    async fn window_for(&self, p: &Value, before: u64, thread: Option<&str>) -> Option<WindowForOut> {
        let t = p.get("target")?;
        let thread = thread?;
        let anchor_id = p.get("anchor").and_then(|a| a.get("id")).and_then(Value::as_str).unwrap_or("");
        let anchor_offset = p.get("anchor").and_then(|a| a.get("offset")).and_then(Value::as_u64);
        let target_kind = t.get("kind").and_then(Value::as_str).unwrap_or("");
        let target_id = t.get("id").and_then(Value::as_str).unwrap_or("");
        // a thread of a linked machine: its page and context come from the mirror (net/farstore.rs), not from this hub's model
        let far = self.far().filter(|f| f.has(thread));
        let bot = if far.is_some() { crate::data::far_bot(self, thread) } else { crate::data::bot_chat(thread) }; // (a bot of a linked machine: its mirror's state says)
        if let Some(f) = &far {
            let far_stamp = f.window_stamp(thread);
            let far_key_opt = if let Some((ref store_path, stamp)) = far_stamp {
                let wkey_ref = WindowPageKeyRef {
                    store_path: store_path.as_path(),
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
                if let Some(hit) = window_page_cache_get(&wkey_ref) {
                    let window = match hit.window.try_load_hot() {
                        Some(w) => w,
                        None => {
                            let h = Arc::clone(&hit);
                            tokio::task::spawn_blocking(prof_carry!(move || h.window.load())).await.ok()?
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
                        sub_log_ready: None,
                    });
                }
                Some(wkey_ref.to_owned())
            } else {
                None
            };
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
            let window_arc = Arc::new(w);
            let pj_arc = Arc::new(pj);
            if let Some(wkey) = far_key_opt {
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
            return Some(WindowForOut {
                window: window_arc,
                page_source: crate::present::thread::CachedPageSource::from_arc(pj_arc),
                bb,
                fp_bb,
                rows_fp,
                page_size,
                fold_boundary,
                sub_log_ready: None,
            });
        }
        let sub_key = crate::agents::bg::log(thread);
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
            } else if let Some(cached) = sub_log_cache_get(&SUB_LOG_CACHE, self.store.path(), thread, sub_n) {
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
                    tokio::task::spawn_blocking(prof_carry!(move || h.window.load())).await.ok()?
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
        // Overlap cold `sub_log` hydration concurrently with window hydration so `rpc.view.open` does not
        // serialize two blocking `store.get_many` reads back-to-back.
        let store = self.store.clone();
        let thread_owned = thread.to_string();
        let epoch_owned = self.epoch.clone();
        let mut req_map = Map::with_capacity(3);
        req_map.insert("target".into(), t.clone());
        if let Some(a) = p.get("anchor") { req_map.insert("anchor".into(), a.clone()); }
        let (hub, rt) = (self.arc(), tokio::runtime::Handle::current());
        let win_fut = tokio::task::spawn_blocking(prof_carry!(move || {
            let (resolved, picks) = ents_snap.pick(32);
            let oldest = picks.picks.iter().min_by_key(|e| e.ord).copied();
            let older_p = if bot {
                oldest.map(|oldest| resolved.page_picks_before_ent(oldest, 32))
            } else {
                None
            };
            // Hydrate both the page and (for bot chats) the older lookbehind slice in a single
            // batched `hydrate_rows` / `store.get_many` call instead of two separate disk reads.
            let (page, bb) = match older_p {
                Some(op) if !op.picks.is_empty() => {
                    let main_len = picks.picks.len();
                    let mut combined = Vec::with_capacity(main_len + op.picks.len());
                    combined.extend_from_slice(&picks.picks);
                    combined.extend_from_slice(&op.picks);
                    let mut all_rows = crate::model::hydrate_rows(&store, &combined, true).ok()?;
                    let mut older_rows = all_rows.split_off(main_len);
                    let page = crate::model::Page {
                        display: picks.display,
                        ids: picks.ids,
                        below: picks.below,
                        above: picks.above,
                        rows: all_rows,
                    };
                    older_rows.retain(|r| r.thread == thread_owned);
                    older_rows.sort_by(|a, b| b.seq.cmp(&a.seq));
                    let bb = match oldest.filter(|_| !crate::present::thread::names_turn(&older_rows)) {
                        // the turn began above these: as far back as it takes (this thread is one that may block)
                        Some(from) => rt.block_on(crate::data::bot_turn_before(&hub, &thread_owned, (from.seq as usize).saturating_sub(1))),
                        None => crate::present::thread::turn_of(&older_rows),
                    };
                    let bb = crate::present::thread::backend_at(bb, &thread_owned, &page.rows);
                    (page, bb)
                }
                _ => {
                    let page = crate::model::Model::hydrate_page(&store, picks).ok()?;
                    let bb = bot && crate::present::thread::backend_at(crate::present::thread::turn_of(&[]), &thread_owned, &page.rows); // the thread begins here
                    (page, bb)
                }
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
        }));
        let (blocking_res, sub_snap) = match sub_snap {
            Some(SubLogSnap::Hydrate { thread, count, snap }) => {
                let (b, hydrated) = tokio::join!(win_fut, self.hydrate_sub_log(thread, count, snap));
                (b, Some(SubLogSnap::Ready(hydrated)))
            }
            other => (win_fut.await, other),
        };
        let blocking = blocking_res.ok()??;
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
    /// with a token to name it. Up to sixteen complete bodies are kept, the last one of the places just left among them.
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
        project_page: Option<std::sync::Arc<crate::present::screen::DeferredProjectPage>>,
        usage: Option<(u64, std::sync::Arc<Value>)>,
        window: Option<std::sync::Arc<Value>>,
        thread_parts: Option<crate::present::thread::DeferredThreadParts>,
        enrich: Option<std::sync::Arc<EnrichPayload>>,
        room_posts: Option<crate::bots::DeferredRoomPosts>,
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
                if let Some(pp) = project_page.as_ref() {
                    crate::present::screen::hydrate_project_page_in_place(sm, pp.as_ref());
                }
                if let Some((_, u)) = usage.as_ref() {
                    crate::present::screen::hydrate_usage_in_place(sm, u.as_ref());
                }
                if let Some(tp) = thread_parts.as_ref() {
                    crate::present::thread::hydrate_thread_parts_in_place(sm, tp);
                }
                if let Some(en) = enrich.as_ref() {
                    en.hydrate_in_place(sm);
                }
                if let Some(rp) = room_posts.as_ref() {
                    rp.hydrate_shown_in_place(sm);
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
        if let Some(Value::Object(shown)) = body.get_mut("shown") { even_keys(shown); }
        let body = Value::Object(body);
        let draft = p["session"]["drafts"][p["session"]["sel"].as_str().unwrap_or("")].as_str().unwrap_or("");
        let mut decoded = None;
        let old = if base.is_empty() {
            None
        } else {
            c.sent.iter().find(|s| s.token == base).and_then(|item| match &item.picture {
                Picture::Current(pic) | Picture::Shell(pic, _) => Some(pic.as_ref()),
                Picture::Previous(bytes) => {
                    decoded = SentPicture::thaw(bytes);
                    decoded.as_ref()
                }
            })
        };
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
                old_project_page: old_s.project_page.as_deref(),
                new_project_page: project_page.as_deref(),
                old_usage: old_s.usage.as_ref().map(|(id, v)| (*id, v.as_ref())),
                new_usage: usage.as_ref().map(|(id, v)| (*id, v.as_ref())),
                old_window: old_s.window.as_deref(),
                new_window: window.as_deref(),
                old_thread_parts: old_s.thread_parts.as_ref(),
                new_thread_parts: thread_parts.as_ref(),
                old_enrich: old_s.enrich.as_deref(),
                new_enrich: enrich.as_deref(),
                old_room_posts: old_s.room_posts.as_ref(),
                new_room_posts: room_posts.as_ref(),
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
                let whole_src = if snap.is_some() || picker_agents.is_some() || thread_entries.is_some() || viewer_mech.is_some() || project_page.is_some() || usage.is_some() || window.is_some() || thread_parts.is_some() || enrich.is_some() || room_posts.is_some() {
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
                        if let Some(pp) = project_page.as_ref() {
                            crate::present::screen::hydrate_project_page_in_place(sm, pp.as_ref());
                        }
                        if let Some((_, u)) = usage.as_ref() {
                            crate::present::screen::hydrate_usage_in_place(sm, u.as_ref());
                        }
                        if let Some(tp) = thread_parts.as_ref() {
                            crate::present::thread::hydrate_thread_parts_in_place(sm, tp);
                        }
                        if let Some(en) = enrich.as_ref() {
                            en.hydrate_in_place(sm);
                        }
                        if let Some(rp) = room_posts.as_ref() {
                            rp.hydrate_shown_in_place(sm);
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
                        if let Some(pp) = project_page.as_ref() {
                            crate::present::screen::hydrate_project_page_in_place(sm, pp.as_ref());
                        }
                        if let Some((_, u)) = usage.as_ref() {
                            crate::present::screen::hydrate_usage_in_place(sm, u.as_ref());
                        }
                        if let Some(tp) = thread_parts.as_ref() {
                            crate::present::thread::hydrate_thread_parts_in_place(sm, tp);
                        }
                        if let Some(en) = enrich.as_ref() {
                            en.hydrate_in_place(sm);
                        }
                        if let Some(rp) = room_posts.as_ref() {
                            rp.hydrate_shown_in_place(sm);
                        }
                    }
                    meta.insert("base".into(), json!("")); meta.insert("token".into(), json!(token));
                    o.insert("viewDelta".into(), Value::Object(meta));
                }
                result
            }
        };
        let target = target_key(&c.target);
        keep_sent(&mut c.sent, SentBody { token, target, picture: Picture::Current(Box::new(SentPicture {
            body, snap, snap_bots_in_body, inv_id, picker_agents, thread_entries, viewer_mech, project_page, usage, window, thread_parts, enrich, room_posts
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

    // These tests clear the same process-wide caches. A concurrent reset between
    // warming a page and checking its next hit invalidates the measurement.
    static WINDOW_CACHE_TEST: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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
    async fn sub_log_incremental_hydration_exact_parity_across_growth_and_sliding_window() {
        let home = crate::plat::tmp::dir("sub-log-inc");
        let sub_key = crate::agents::bg::log("t1");
        let mut lines = String::new();
        lines.push_str("{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"P\",\"root\":\"/tmp\",\"at\":1}\n");
        lines.push_str("{\"$\":\"ThreadCreated\",\"id\":\"t1\",\"project\":\"p1\",\"title\":\"T1\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1}\n");
        lines.push_str(&format!(
            "{{\"$\":\"ActivityLogged\",\"thread\":\"{sub_key}\",\"act\":\"a0\",\"tone\":\"c1\",\"kind\":\"start:subagent\",\"summary\":\"Explore repo\",\"at\":100}}\n"
        ));
        lines.push_str(&format!(
            "{{\"$\":\"ActivityLogged\",\"thread\":\"{sub_key}\",\"act\":\"a1\",\"tone\":\"c1\",\"kind\":\"about\",\"summary\":\"{{\\\"type\\\":\\\"research\\\",\\\"model\\\":\\\"sonnet\\\",\\\"prompt\\\":\\\"Check files\\\"}}\",\"at\":101}}\n"
        ));
        for i in 0..200u64 {
            lines.push_str(&format!(
                "{{\"$\":\"ActivityLogged\",\"thread\":\"{sub_key}\",\"act\":\"s{i}\",\"tone\":\"c1\",\"kind\":\"Read\",\"summary\":\"file_{i}.rs\",\"at\":{}}}\n",
                102 + i
            ));
        }
        std::fs::write(home.join("events.jsonl"), lines).unwrap();

        let cfg = crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let h = Hub::start(cfg, std::sync::Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();

        let oracle = |h: &Arc<Hub>| {
            let h = h.clone();
            let sub_key = sub_key.clone();
            async move {
                let rows: Vec<(String, String, String, u64)> = h
                    .tail(&sub_key, crate::present::panels::SUB_WINDOW)
                    .await
                    .into_iter()
                    .map(|r| (r.role, r.akind, r.text, r.at))
                    .collect();
                crate::present::panels::sub_log(&rows)
            }
        };

        // 1. Cold hydration (202 entries).
        let v1 = h.sub_log_for("t1").await;
        assert_eq!(v1["calls"], oracle(&h).await);

        // 2. Append 5 entries -> incremental hydration must match full oracle bit-for-bit.
        for i in 200..205u64 {
            h.commit(&json!({"$":"ActivityLogged","thread":sub_key,"act":format!("s{i}"),"tone":"c1","kind":"Grep","summary":format!("pat_{i}"),"at":102 + i})).await.unwrap();
        }
        let v2 = h.sub_log_for("t1").await;
        assert_eq!(v2["calls"], oracle(&h).await);
        assert_eq!(v2["calls"]["c1"]["steps"], json!(205));

        // 3. Push past SUB_WINDOW (600) so the window slides -> incremental hydration must match full oracle bit-for-bit.
        let mut batch = Vec::new();
        for i in 205..620u64 {
            batch.push(json!({"$":"ActivityLogged","thread":sub_key,"act":format!("s{i}"),"tone":"c1","kind":"Bash","summary":format!("cmd_{i}"),"at":102 + i}));
        }
        h.commit_many(&batch).await.unwrap();
        let v3 = h.sub_log_for("t1").await;
        assert_eq!(v3["calls"], oracle(&h).await);

        // 4. Append 2 more past SUB_WINDOW (end + outcome) -> incremental hydration must match full oracle bit-for-bit.
        h.commit_many(&[
            json!({"$":"ActivityLogged","thread":sub_key,"act":"out1","tone":"c1","kind":"outcome","summary":"{\"summary\":\"done\",\"usage\":{\"total_tokens\":1234}}","at":900}),
            json!({"$":"ActivityLogged","thread":sub_key,"act":"end1","tone":"c1","kind":"end","summary":"completed","at":901}),
        ]).await.unwrap();
        let v4 = h.sub_log_for("t1").await;
        assert_eq!(v4["calls"], oracle(&h).await);
        assert_eq!(v4["calls"]["c1"]["end"], json!("completed"));
        assert_eq!(v4["calls"]["c1"]["tokens"], json!(1234));

        let _ = std::fs::remove_dir_all(&home);
    }

    #[tokio::test]
    async fn far_window_for_cache_hit_invalidation_and_bench() {
        use crate::net::far::Item;
        use crate::net::farstore::FarStore;
        use std::time::Instant;

        let _cache_guard = WINDOW_CACHE_TEST.lock().await;
        let home = crate::plat::tmp::dir("far-window-cache");
        let cfg = crate::hub::Cfg {
            home: home.to_path_buf(),
            version: "0.1.0".into(),
            commit: "c".into(),
            listen: "127.0.0.1:0".into(),
            os: "linux".into(),
            arch: "x64".into(),
        };
        let h = Hub::start(cfg, std::sync::Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let fs = FarStore::open(&home).unwrap();
        let mut items = vec![
            Item { n: 1, c: json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/tmp","at":1}) },
            Item { n: 2, c: json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Far T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}) },
        ];
        for i in 0..40u64 {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            items.push(Item {
                n: 3 + i,
                c: json!({"$":"MessagePosted","thread":"t1","msg":format!("fm{i}"),"role":role,"text":format!("far message {i}"),"at":10 + i}),
            });
        }
        fs.take("L1", "ep1", 0, 42, &items).unwrap();
        h.set_far(fs.clone());
        clear_window_page_cache_for_test();

        let req = json!({"target": {"kind": "thread", "id": "L1~t1"}});
        // 1. Cold miss populates WINDOW_PAGE_CACHE
        let s0 = fs.cache_stats();
        let w1 = h.window_for(&req, 0, Some("L1~t1")).await.unwrap();
        let s1 = fs.cache_stats();
        assert_eq!(s1.misses - s0.misses, 1, "cold far window_for must read FarStore::page once");

        // 2. Warm hit skips FarStore::page completely (0 hits & 0 misses on FarStore)
        let w2 = h.window_for(&req, 0, Some("L1~t1")).await.unwrap();
        let s2 = fs.cache_stats();
        assert_eq!(s2, s1, "warm far window_for must hit WINDOW_PAGE_CACHE without calling FarStore::page");
        assert_eq!(*w1.window, *w2.window);
        assert_eq!(w1.rows_fp, w2.rows_fp);

        // 3. New message via FarStore::take invalidates stamp immediately
        fs.take("L1", "ep1", 42, 43, &[Item {
            n: 43,
            c: json!({"$":"MessagePosted","thread":"t1","msg":"fm_new","role":"assistant","text":"brand new far reply","at":100}),
        }]).unwrap();
        let w3 = h.window_for(&req, 0, Some("L1~t1")).await.unwrap();
        assert_ne!(w3.rows_fp, w2.rows_fp, "new far message must invalidate far window_for cache");
        assert!(w3.window.to_string().contains("fm_new"), "updated far window must include new message");

        // 4. Epoch reset invalidates via unique mirror cache_key_path even with identical line count
        fs.take("L1", "ep2", 0, 3, &[
            Item { n: 1, c: json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/tmp","at":1}) },
            Item { n: 2, c: json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Far T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}) },
            Item { n: 3, c: json!({"$":"MessagePosted","thread":"t1","msg":"fm_ep2","role":"user","text":"epoch 2","at":200}) },
        ]).unwrap();
        let w_ep2 = h.window_for(&req, 0, Some("L1~t1")).await.unwrap();
        assert!(w_ep2.window.to_string().contains("fm_ep2"), "epoch reset must invalidate far window_for cache");

        // 5. Microbenchmark: 100 calls uncached (clearing cache each time) vs 100 cached calls
        let iters = 100usize;
        let t0 = Instant::now();
        for _ in 0..iters {
            clear_window_page_cache_for_test();
            let _ = h.window_for(&req, 0, Some("L1~t1")).await.unwrap();
        }
        let uncached_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let _ = h.window_for(&req, 0, Some("L1~t1")).await.unwrap();
        let t0 = Instant::now();
        for _ in 0..iters {
            let _ = h.window_for(&req, 0, Some("L1~t1")).await.unwrap();
        }
        let cached_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        eprintln!(
            "BENCH view.window_for (far thread, {iters} calls): uncached={uncached_ms:.3} ms | cached={cached_ms:.3} ms ({:.1}x faster)",
            uncached_ms / cached_ms.max(0.0001)
        );
        assert!(cached_ms < uncached_ms, "cached far window_for must be faster than uncached");

        let _ = std::fs::remove_dir_all(&home);
    }

}

#[cfg(test)]
mod read_tests {
    use super::*;
    #[test] fn client_supplied_hub_fields_are_stripped() {
        let mut p = json!({"target": {"kind": "thread", "id": "t1"}, "window": {"ids": ["x"]}, "page": {"rows": []}, "reads": [1], "local": {"a": "b"}, "wants": [2], "designDesktop": 3, "noOverlay": true, "session": {}});
        assert_eq!(design_desktop(true, &json!({"kind":"desktop"}), 2), Some(2));
        assert_eq!(design_desktop(false, &json!({"kind":"desktop"}), 2), None);
        assert_eq!(design_desktop(true, &json!({"kind":"mobile"}), 2), None);
        strip_hub_owned(&mut p);
        assert_eq!(p, json!({"target": {"kind": "thread", "id": "t1"}, "session": {}}));
    }
    #[test] fn the_policys_verdicts_become_errors() {
        assert_eq!(policy_error(&json!({"refused": true})), Some("INVALID_REQUEST"));
        assert_eq!(policy_error(&json!({"stale": true})), Some("STALE_VIEW"));
        assert_eq!(policy_error(&json!({"remoteReady": true, "stale": false})), None);
        assert_eq!(policy_error(&json!({"remoteReady": true})), None);
    }
}
