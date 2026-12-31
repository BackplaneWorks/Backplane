//! Swarms (docs/SWARM.md): a permanent room whose members are threads, peers with no lead. Threads are room members beside bots
//! (`thread:<id>`); every room post goes through the guards (`gate`); a member thread hears the board in batches (`give`); a claim takes
//! hub locks; a synthesis ends the swarm and is reported to whoever started it. The client requests `swarm.*` are here too.
use super::gate::{self, Budget, PostMeta, Verdict, LIMITS};
use crate::present::swarm_need as need;
use super::post::{Heard, Pending, RoomRef};
use super::rpc::{now_s, Bots};
use super::world::{Room, World, THREAD};
use super::{adopt, far::gs, xswarm};
use crate::agents::first;
use crate::net::far as farid;
use crate::api::{Caller, Fut, RpcHandler};
use crate::hub::Hub;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// Two-generation bounded cache of parsed `RoomPosted` JSON events keyed by `(store_id, 0-based line)`.
type SwarmEventCache = crate::retained::Cache<(u64, usize), Arc<Value>, 2048, { 4 << 20 }>;
static SWARM_EVENT_CACHE: OnceLock<Mutex<SwarmEventCache>> = OnceLock::new();

/// A read can skip a bad line and backfill from older posts. Only cache the exact requested tail.
/// World lines are one-based, store indices zero-based.
pub(super) fn complete_tail(lines: &[usize], limit: usize, posts: &[(usize, Arc<Value>)]) -> bool {
    lines[lines.len().saturating_sub(limit)..].iter().copied().eq(posts.iter().map(|(i, _)| i + 1))
}

pub(super) fn read_room_events_from_store(store: &crate::store::Store, lines: &[usize], limit: usize, stop_id: &str) -> Vec<(usize, Arc<Value>)> {
    if lines.is_empty() || limit == 0 { return vec![] }
    let store_id = store.instance_id();
    let cache = SWARM_EVENT_CACHE.get_or_init(Default::default);
    let mut out: Vec<(usize, Arc<Value>)> = Vec::with_capacity(limit.min(lines.len()));
    let mut cursor = lines.len();
    while cursor > 0 && out.len() < limit {
        let need = limit - out.len();
        let start = cursor.saturating_sub(need);
        // Reverse slice of candidate 0-based line indices (newest first).
        let cand: Vec<usize> = lines[start..cursor].iter().rev().filter(|&&l| l > 0).map(|&l| l - 1).collect();
        cursor = start;
        if cand.is_empty() { continue }
        let mut resolved: Vec<Option<Arc<Value>>> = vec![None; cand.len()];
        let mut missing_pos: Vec<(usize, usize)> = Vec::new();
        {
            let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
            for (pos, &idx) in cand.iter().enumerate() {
                if let Some(v) = g.get((store_id, idx)) {
                    resolved[pos] = Some(v);
                } else {
                    missing_pos.push((pos, idx));
                }
            }
        }
        if !missing_pos.is_empty() {
            let idxs: Vec<usize> = missing_pos.iter().map(|&(_, idx)| idx).collect();
            let raws: Vec<Option<String>> = match store.get_many(&idxs) {
                Ok(v) => v.into_iter().map(Some).collect(),
                Err(_) => idxs.iter().map(|&i| store.get(i).ok()).collect(),
            };
            let mut to_cache: Vec<(usize, usize, Arc<Value>)> = Vec::with_capacity(missing_pos.len());
            for ((pos, idx), raw_opt) in missing_pos.into_iter().zip(raws) {
                if let Some(raw) = raw_opt {
                    if let Ok(e) = serde_json::from_str::<Value>(&raw) {
                        let arc = Arc::new(e);
                        resolved[pos] = Some(Arc::clone(&arc));
                        to_cache.push((idx, crate::json_budget::weight(&arc), arc));
                    }
                }
            }
            if !to_cache.is_empty() {
                let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
                for (idx, cost, arc) in to_cache {
                    g.put((store_id, idx), arc, cost);
                }
            }
        }
        let mut stopped = false;
        for (idx, val_opt) in cand.into_iter().zip(resolved) {
            let Some(e) = val_opt else { continue };
            if !stop_id.is_empty() && gs(&e, "id") == stop_id { stopped = true; break }
            out.push((idx, e));
            if out.len() >= limit { break }
        }
        if stopped { break }
    }
    out.reverse();
    out
}

fn read_room_events_until_from_store(store: &crate::store::Store, lines: &[usize], limit: usize, targets: &HashSet<String>) -> Vec<(usize, Arc<Value>)> {
    if lines.is_empty() || limit == 0 { return vec![] }
    let store_id = store.instance_id();
    let cache = SWARM_EVENT_CACHE.get_or_init(Default::default);
    let mut rem: HashSet<&str> = targets.iter().map(String::as_str).collect();
    let mut out: Vec<(usize, Arc<Value>)> = Vec::new();
    let mut cursor = lines.len();
    let mut chunk_size = 8usize;
    while cursor > 0 && out.len() < limit && !rem.is_empty() {
        let need = (limit - out.len()).min(chunk_size);
        let start = cursor.saturating_sub(need);
        let cand: Vec<usize> = lines[start..cursor].iter().rev().filter(|&&l| l > 0).map(|&l| l - 1).collect();
        cursor = start;
        if cand.is_empty() { continue }
        let mut resolved: Vec<Option<Arc<Value>>> = vec![None; cand.len()];
        {
            let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
            for (pos, &idx) in cand.iter().enumerate() {
                if let Some(v) = g.get((store_id, idx)) {
                    resolved[pos] = Some(v);
                }
            }
        }
        // Consume any contiguous cached prefix first; if cached entries alone satisfy all
        // targets, avoid fetching the rest of the chunk from disk.
        let mut consumed = 0usize;
        let mut stopped = false;
        while consumed < cand.len() {
            let Some(e) = resolved[consumed].take() else { break };
            rem.remove(gs(&e, "id"));
            out.push((cand[consumed], e));
            consumed += 1;
            if rem.is_empty() || out.len() >= limit {
                stopped = true;
                break;
            }
        }
        if stopped { break }
        if consumed < cand.len() {
            let mut missing_pos: Vec<(usize, usize)> = Vec::new();
            for pos in consumed..cand.len() {
                if resolved[pos].is_none() {
                    missing_pos.push((pos, cand[pos]));
                }
            }
            if !missing_pos.is_empty() {
                let idxs: Vec<usize> = missing_pos.iter().map(|&(_, idx)| idx).collect();
                let raws: Vec<Option<String>> = match store.get_many(&idxs) {
                    Ok(v) => v.into_iter().map(Some).collect(),
                    Err(_) => idxs.iter().map(|&i| store.get(i).ok()).collect(),
                };
                let mut to_cache: Vec<(usize, usize, Arc<Value>)> = Vec::with_capacity(missing_pos.len());
                for ((pos, idx), raw_opt) in missing_pos.into_iter().zip(raws) {
                    if let Some(raw) = raw_opt {
                        if let Ok(e) = serde_json::from_str::<Value>(&raw) {
                            let arc = Arc::new(e);
                            resolved[pos] = Some(Arc::clone(&arc));
                            to_cache.push((idx, crate::json_budget::weight(&arc), arc));
                        }
                    }
                }
                if !to_cache.is_empty() {
                    let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
                    for (idx, cost, arc) in to_cache {
                        g.put((store_id, idx), arc, cost);
                    }
                }
            }
            for pos in consumed..cand.len() {
                let Some(e) = resolved[pos].take() else { continue };
                rem.remove(gs(&e, "id"));
                out.push((cand[pos], e));
                if rem.is_empty() || out.len() >= limit {
                    stopped = true;
                    break;
                }
            }
            if stopped { break }
        }
        chunk_size = if chunk_size < 32 { 32 } else { limit };
    }
    out.reverse();
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct PostRenderKey {
    store_id: u64,
    line: usize,
    proj_hash: u64,
    is_far_room: bool,
}

// Share a ten-second window across both caches. A page must never extend the life
// of a post it reused. None means that the text has no file checks to repeat.
const LINK_WINDOW_S: u64 = 10;

struct CachedPostRender {
    link_window: Option<u64>,
    proj_root: String,
    copy: Option<Value>,
    blocks: Option<Value>,
    mimg_paths: Option<Value>,
    thread_images: Option<Value>,
    /// `None` = not computed yet; `Some(None)` = empty; `Some(Some(v))` = non-empty `linkFiles`.
    link_files: Option<Option<Value>>,
}

/// Two-generation bounded cache of rendered fields for swarm posts.
type SwarmPostCache = crate::retained::Cache<PostRenderKey, Arc<CachedPostRender>, 256, { 512 << 10 }>;
impl CachedPostRender {
    fn cost(&self) -> usize {
        let fields = [self.copy.as_ref(), self.blocks.as_ref(), self.mimg_paths.as_ref(),
            self.thread_images.as_ref(), self.link_files.as_ref().and_then(Option::as_ref)];
        std::mem::size_of_val(self) + self.proj_root.capacity()
            + fields.into_iter().flatten().map(crate::json_budget::weight).sum::<usize>()
    }
}
static SWARM_POST_CACHE: OnceLock<Mutex<SwarmPostCache>> = OnceLock::new();

#[derive(Clone, Debug, PartialEq, Eq)]
struct SwarmRoomPostsKey {
    store_id: u64,
    room: String,
    limit: usize,
    lines_len: usize,
    tail_hash: u64,
    proj_root: String,
    home_dir: std::path::PathBuf,
    home: Option<String>,
    me: String,
    colors: Vec<(String, String)>,
    x_names: Option<(String, Vec<String>, Vec<String>)>,
    is_far_room: bool,
}

struct SwarmPostNames {
    links: crate::present::reflabel::Seen,
    // A post can outlast its author's membership, even the last remote membership.
    machines: HashMap<String, String>,
}

struct SwarmRoomPostsCached {
    link_window: Option<u64>,
    key: SwarmRoomPostsKey,
    id: u64,
    posts: Arc<Value>,
    ats: Vec<u64>,
    eval_now: u64,
    valid_until: u64,
    names: Arc<SwarmPostNames>,
}

const SWARM_ROOM_POSTS_CACHE_CAP: usize = 16;
static SWARM_ROOM_POSTS_CACHE: Mutex<Vec<SwarmRoomPostsCached>> = Mutex::new(Vec::new());

fn hash_str(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn render_post_fields(e: &Value, proj_root: &str, is_far_room: bool, need_link_files: bool, window: u64) -> CachedPostRender {
    let text = e["text"].as_str().unwrap_or("");
    let guard = e["guard"] == true;
    let c = crate::md::copy::spans(text);
    let copy = if c.is_empty() { None } else { Some(json!(c)) };
    let relative = std::cell::Cell::new(false);
    let (blocks, mimg_paths, thread_images, link_files) = if guard {
        (None, None, None, Some(None))
    } else {
        let mut blks = crate::present::thread::md_blocks(text);
        if proj_root.is_empty() {
            crate::md::links::filter_file_links(&mut blks, &|_| false);
        } else if !is_far_room {
            let roots = [proj_root];
            crate::md::links::filter_file_links(&mut blks, &|href| {
                relative.set(true); // even rejected links can become files later
                crate::present::filelink::rel_exists_in_roots(&roots, href)
            });
        }
        let (mp, ti) = if crate::files::mimg::may(text) {
            let imgs = crate::files::mimg::paths(text);
            if imgs.is_empty() {
                (None, None)
            } else {
                let id = e["id"].as_str().unwrap_or("");
                let ti_vec = crate::present::thread::images_for_paths(id, &imgs);
                (Some(json!(imgs)), Some(json!(ti_vec)))
            }
        } else {
            (None, None)
        };
        let lf = if need_link_files {
            let v = crate::files::share::linkable(text);
            Some(if v.is_empty() { None } else { Some(json!(v)) })
        } else {
            None
        };
        (Some(json!(blks)), mp, ti, lf)
    };
    let absolute = !guard && text.contains('/') && !crate::files::share::candidates(text).is_empty();
    let link_window = (relative.get() || absolute).then_some(window);
    CachedPostRender { link_window, proj_root: proj_root.to_string(), copy, blocks, mimg_paths, thread_images, link_files }
}

fn get_or_render_post(store_id: u64, line: usize, e: &Value, proj_root: &str, proj_hash: u64, is_far_room: bool, need_link_files: bool, window: u64) -> Arc<CachedPostRender> {
    let key = PostRenderKey { store_id, line, proj_hash, is_far_room };
    let cache = SWARM_POST_CACHE.get_or_init(Default::default);
    let hit = cache.lock().unwrap_or_else(|e| e.into_inner()).get_if(key, |p| p.proj_root == proj_root && p.link_window.is_none_or(|w| w == window));
    if let Some(hit) = hit {
        if !need_link_files || hit.link_files.is_some() {
            return hit;
        }
        // Upgrade a Board-cached entry with `link_files` for RoomPage without re-running markdown/copy/mimg.
        let text = e["text"].as_str().unwrap_or("");
        let lf = crate::files::share::linkable(text);
        let upgraded = Arc::new(CachedPostRender {
            link_window: hit.link_window,
            proj_root: hit.proj_root.clone(),
            copy: hit.copy.clone(),
            blocks: hit.blocks.clone(),
            mimg_paths: hit.mimg_paths.clone(),
            thread_images: hit.thread_images.clone(),
            link_files: Some(if lf.is_empty() { None } else { Some(json!(lf)) }),
        });
        cache.lock().unwrap_or_else(|e| e.into_inner()).put(key, Arc::clone(&upgraded), upgraded.cost());
        return upgraded;
    }
    let rendered = Arc::new(render_post_fields(e, proj_root, is_far_room, need_link_files, window));
    cache.lock().unwrap_or_else(|e| e.into_inner()).put(key, Arc::clone(&rendered), rendered.cost());
    rendered
}

#[derive(Clone, Copy)]
pub(super) enum BoardMode {
    Agent,
    Board,
    RoomPage { now: u64 },
}

type Res = (bool, Value);
fn fail(m: &str) -> Res { (false, json!({"error":m})) }

/// A thread as a swarm sees it (agents' world): its agent, turn, whether it waits on the person, and where it works.
#[derive(Clone, Debug, Default)]
pub struct ThreadInfo { pub provider: String, pub model: String, pub title: String, pub turn: String, pub asking: bool, pub gone: bool, pub project: String, pub root: String,
    /// settled: joining a swarm makes it active again (bots/adopt.rs)
    pub settled: bool,
    /// the plain words of the error its newest turn ended on (agents world `T.why`), "" while it runs or ended well
    pub why: String,
    /// the work it owns between turns (background work, a watched work_run, a wake it set): a member that owns some is not idle
    pub busy: u64 }
impl ThreadInfo {
    /// the chip's word: working, waiting (an ask open), failed, monitoring (its turn is over, work it owns still runs: a landing, a build), idle
    pub fn word(&self) -> &'static str { if self.gone { "removed" } else if self.asking { "waiting" } else { match self.turn.as_str() { "running" => "working", "failed" => "failed", _ if self.busy > 0 => "monitoring", _ => "idle" } } }
}

/// One clock per room. Peers with the same deadline share a timer and board snapshot.
#[derive(Default)]
struct RoomClock {
    last: HashMap<String, u64>,
    due: HashMap<String, u64>,
}
#[derive(Default)]
pub struct Give {
    me: OnceLock<Weak<Bots>>,
    pub(super) members: std::sync::RwLock<HashSet<String>>,
    clocks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<RoomClock>>>>,
    /// Posts released by a resume, each member's to hear with its next batch.
    pub(crate) released: Mutex<HashMap<(String, String), Vec<Arc<Value>>>>,
    /// Existing threads (room, thread) that are in the room and have not had their brief yet: the board gives them nothing until then (bots/adopt.rs).
    pub(super) joining: Mutex<HashSet<(String, String)>>,
}
impl Give {
    fn clock(&self, room: &str) -> Arc<tokio::sync::Mutex<RoomClock>> {
        self.clocks.lock().unwrap().entry(room.to_owned()).or_default().clone()
    }
}

pub const NAMES: [&str; 2] = ["swarm_create", "swarm_control"];
pub const MAX_MEMBERS: usize = 128;

/// The lock a claim on `file` takes: a KiCad board or schematic's own design lock (agents/design.rs), else `file-<fnv64 of the path from the root>`.
pub fn lock_for(root: &str, file: &str) -> String {
    use crate::files::kicad::canonical as kc;
    let win = crate::plat::dirs::win_abs;
    // A Windows project (this hub's, or another machine's) may have its files named by their full path or with either slash:
    // each spelling is made the path from the root, so one file is one lock.
    let given = if win(root) || win(file.trim()) { file.trim().replace('\\', "/") } else { file.trim().to_string() };
    let base = root.trim_end_matches(['/', '\\']);
    let inside = given.get(..base.len()).filter(|h| win(root) && h.eq_ignore_ascii_case(&base.replace('\\', "/")));
    let rel = inside.and_then(|h| given[h.len()..].strip_prefix('/')).unwrap_or(&given).trim_start_matches("./");
    let abs = if rel.starts_with('/') || win(rel) || root.is_empty() { rel.to_string() } else { format!("{}/{rel}", root.trim_end_matches('/')) };
    let doc = kc::doc_of(&kc::route(&abs));
    if !doc.is_empty() && kc::is_document(&doc) { return kc::doc_lock(&doc) }
    let key = abs.strip_prefix(root).unwrap_or(&abs).trim_start_matches('/').to_string();
    format!("file-{:016x}", crate::ckpt::fnv(key.as_bytes()))
}

/// The board as `room_read` gives it to an agent, which reads it again with every later request: without what says nothing or stands beside it already.
/// A member's `member` is its thread, its `label` its name (`name@machine` for one elsewhere, kept), its title the one made of its name and the room's; no
/// `machine` is this one. Colors are the clients'.
pub(crate) fn for_agents(board: &mut Value) {
    let room = gs(&board["room"], "name").to_string();
    let empty = |v: &Value| v.is_null() || v == "" || v.as_array().is_some_and(Vec::is_empty);
    for list in ["members", "claims"] {
        for row in board[list].as_array_mut().into_iter().flatten() {
            let twice: Vec<&str> = [("color", true), ("member", gs(row, "member").strip_prefix(THREAD) == Some(gs(row, "thread"))), ("label", gs(row, "label") == gs(row, "name")),
                ("title", gs(row, "title") == member_title(gs(row, "name"), &room))].into_iter().filter(|x| x.1).map(|x| x.0).collect();
            if let Some(o) = row.as_object_mut() { o.retain(|k, v| !twice.contains(&k.as_str()) && !empty(v)) }
        }
    }
    if let Some(o) = board["room"].as_object_mut() { o.retain(|_, v| !empty(v)) }
}

/// The brief every member starts with (its first message, with the seed after it).
/// A member's thread title: its name (its role) first, then the swarm's topic. In the sidebar's narrow row the topic, the same for every
/// member, came first and the part that tells them apart was cut ("Review the amp · l…"). Older members keep the title they were made with.
pub fn member_title(name: &str, topic: &str) -> String { format!("{name} · {topic}") }
pub fn brief_for_tier(topic: &str, room: &str, goal: &str, me: &str, role: &str, peers: &[String], joining: bool, tier: crate::agents::tier::ModelTier) -> String {
    let n = peers.len() + 1;
    let peer_list = if peers.is_empty() { String::new() } else { format!(", with {}", peers.join(", ")) };
    let role_s = if role.is_empty() { String::new() } else { format!("; role: {role}") };
    let goal_s = if goal.is_empty() { String::new() } else { format!("Goal: {goal}. ") };
    if tier.is_frontier() {
        return format!(
            "You are {me} (1 of {n} equal peers in swarm \"{topic}\", room `{room}`{peer_list}{role_s}). {goal_s}\
Use `room_post {{room: \"{room}\", text, tags}}` (`idea|critique|question|claim|done|synthesis`, `reply`) and `room_read {{room: \"{room}\", since}}`. \
Before editing files, post a `claim` with `files` (project-relative) and work only on claimed files; post `done` (replying to your claim) to release locks. \
Use `@name` to ping a peer; the person's posts steer everyone. End your turn when waiting (posts arrive automatically; never poll). \
Repeating yourself or chatting without claiming/finishing pauses the swarm. When the goal is met, any peer posts `synthesis` to conclude.",
        ) + if joining { "\n\nSwarm already in progress: call `room_read` first." } else { "" };
    }
    format!("You are {me}, one of {n} peers in the swarm \"{topic}\" (room {room}){}{}. {}There is no boss: nobody assigns you work and you report to nobody; you are all equals. \
The board is the room: post ideas, critiques, questions, claims and results with room_post {{room: \"{room}\", text, tags}} (tags: idea, critique, question, claim, done, synthesis; reply: the id of the post you answer), and read it with room_read {{room: \"{room}\", since}}. \
Build on each other's ideas and say whose you build on. Before you change anything, post a claim naming the files (files: [paths from the project root]) and work only on what you claimed; post done (reply: your claim) when it is finished, which frees it. \
@name gets one peer's attention. The person may post too: their word steers everyone. Posts come to you by themselves, a few at a time: end your turn when you are waiting on others instead of polling. \
Keep posts short and new: repeating yourself or talking without claiming or finishing anything pauses the swarm. When the goal is met, any of you may post a synthesis (tag synthesis): the outcome and the decisions, which ends the swarm.",
        peer_list,
        if role.is_empty() { String::new() } else { format!("; your strength: {role}") },
        if goal.is_empty() { String::new() } else { format!("The goal: {goal}. ") })
        + if joining { "\n\nYou join a swarm already under way: room_read the board first." } else { "" }
}

/// What a member is given: the posts it has not heard, oldest first.
fn batch_note(room: &Room, posts: &[&Value]) -> String {
    use std::fmt::Write;
    let mut s = format!("[#{}] {} new post{} on the board (room {}):", room.name, posts.len(), if posts.len() == 1 { "" } else { "s" }, room.id);
    // Reserve the authors and post ids first. Share the remaining bytes across the batch
    // so a long first post cannot crowd the last peer (or an urgent mention) out of the note.
    let mut lines = Vec::with_capacity(posts.len());
    let mut left = 12000usize;
    let mut clipped = false;
    for &p in posts {
        let who = if p["guard"] == true { "hub" } else { gs(p, "from") };
        let mut line = format!("\n- {who}");
        if let Some(tags) = p["tags"].as_array().filter(|a| !a.is_empty()) {
            let _ = write!(line, " [{}]", tags.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "));
        }
        let _ = write!(line, " ({}", gs(p, "id"));
        let reply = gs(p, "reply");
        if !reply.is_empty() { let _ = write!(line, ", re {reply}"); }
        line.push_str("): ");
        if line.len() > left { clipped = true; break }
        left -= line.len();
        lines.push((line, gs(p, "text")));
    }
    let mut remaining = lines.len();
    for (line, text) in lines {
        let bytes = left / remaining;
        let end = text.char_indices().take_while(|(i, c)| i + c.len_utf8() <= bytes)
            .take(1500).last().map_or(0, |(i, c)| i + c.len_utf8());
        s.push_str(&line);
        s.push_str(&text[..end]);
        left -= end;
        remaining -= 1;
        clipped |= end < text.len();
    }
    if clipped { s.push_str("\n- … (room_read for the rest)") }
    if room.paused() && !room.ended() { s.push_str(&format!("\nThe swarm is paused ({}): nobody is woken by posts until the person resumes it.", room.reason)) }
    if room.ended() { s.push_str("\nThe swarm is over: nothing more is needed from you here.") }
    else { s.push_str(&format!("\nAnswer with room_post {{room: \"{}\"}} when you have something new; end your turn when you are waiting on others.", room.id)) }
    s
}

fn member_meta(w: &World, room: &str, member: &str) -> Value { serde_json::from_str(&w.setting(&format!("room.member.{room}.{member}"), "")).unwrap_or(Value::Null) }
/// (member, name) of every member: a thread's short name, a bot's name
pub fn names(w: &World, room: &Room) -> Vec<(String, String)> {
    room.members.iter().map(|m| { let n = if m.starts_with(THREAD) { member_meta(w, &room.id, m)["name"].as_str().unwrap_or("peer").to_string() } else { w.bot(m).map(|b| b.name.clone()).unwrap_or_else(|| m.clone()) }; (m.clone(), n) }).collect()
}
pub(super) fn mentioned_members(w: &World, room: &Room, text: &str) -> Vec<String> {
    if !text.contains('@') { return Vec::new() }
    gate::mentions(&crate::agents::refs::mask_header_mentions(text), &names(w, room))
}
fn tags_arg(a: &Value) -> Vec<String> {
    match a.get("tags") { Some(Value::Array(v)) => v.iter().filter_map(Value::as_str).map(str::to_string).collect(), Some(Value::String(s)) => s.split([',', ' ']).filter(|x| !x.is_empty()).map(str::to_string).collect(), _ => vec![] }
}
fn files_arg(a: &Value) -> Vec<String> {
    let v: Vec<String> = match a.get("files") { Some(Value::Array(v)) => v.iter().filter_map(Value::as_str).map(str::to_string).collect(), Some(Value::String(s)) => s.split([',', '\n']).map(str::to_string).collect(), _ => vec![] };
    let mut out: Vec<String> = vec![]; for f in v { let f = f.trim().to_string(); if !f.is_empty() && !f.contains("..") && !out.contains(&f) && out.len() < 32 { out.push(f) } } out
}

/// Who posts: the room member it is (`thread:<id>` or a bot's id), the key the guards count it by, its shown name, its thread, its hop, and whether it is a bot.
pub struct Who { pub member: String, pub meta: String, pub name: String, pub thread: String, pub hop: u64, pub bot: bool,
    /// the id its post is logged under when another machine forwarded it (bots/xswarm.rs: the same for every try); "" for a post made here
    pub mid: String }

/// A claim as kept in `room.claim.<room>.<post>`.
fn claim_key(room: &str, post: &str) -> String { format!("room.claim.{room}.{post}") }
pub(super) fn claim_key_of(room: &str, post: &str) -> String { claim_key(room, post) }
pub(super) fn claims_of(w: &World, room: &str) -> Vec<(String, Value)> { claims(w, room) }
pub(super) fn claims_from_settings(settings: &crate::ckpt::DiskMap, room: &str) -> Vec<(String, Value)> {
    let p = format!("room.claim.{room}.");
    let mut v: Vec<(String, Value)> = settings.entries_with_prefix(&p).into_iter().filter(|(_, x)| !x.is_empty()).filter_map(|(k, x)| {
        let mut c = serde_json::from_str::<Value>(&x).ok()?;
        c["_key"] = json!(k);
        Some((k[p.len()..].to_string(), c))
    }).collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}
pub(super) fn need_key(room: &str) -> String { need::key(room) }
/// a member's name on the board
pub(super) fn member_name(w: &World, room: &str, member: &str) -> String { member_name_from_settings(&w.settings, room, member) }
pub(super) fn member_name_from_settings(settings: &crate::ckpt::DiskMap, room: &str, member: &str) -> String {
    let raw = settings.get(&format!("room.member.{room}.{member}")).map(|s| s.into_owned()).unwrap_or_default();
    serde_json::from_str::<Value>(&raw).ok().and_then(|v| v["name"].as_str().map(str::to_string)).unwrap_or_else(|| "peer".to_string())
}
fn claims(w: &World, room: &str) -> Vec<(String, Value)> { claims_from_settings(&w.settings, room) }

/// The hub's need facts of a swarm (present/swarm_need.rs `key`): who a pause is for, the budget part that ran out, the members that failed and why.
fn need_rec_settings(settings: &crate::ckpt::DiskMap, room: &str) -> Value {
    let raw = settings.get(&need::key(room)).map(|s| s.into_owned()).unwrap_or_default();
    serde_json::from_str::<Value>(&raw).ok().filter(Value::is_object).unwrap_or_else(|| json!({}))
}
fn need_rec(w: &World, room: &str) -> Value { need_rec_settings(&w.settings, room) }
fn need_ev(room: &str, rec: &Value, now: u64) -> Value {
    let empty = rec.as_object().map_or(true, |o| o.iter().all(|(_, v)| v.is_null() || v == &json!("") || v == &json!([])));
    json!({"$":"SettingSet","key":need::key(room),"value":if empty { String::new() } else { rec.to_string() },"at":now})
}
/// the pause's facts in `rec`: for whom and which budget part (none: the pause is over)
fn with_pause(rec: &Value, to: Option<(&str, &str)>) -> Value {
    let mut r = rec.clone(); let o = r.as_object_mut().unwrap();
    match to { Some((f, part)) => { o.insert("for".into(), json!(f)); if part.is_empty() { o.remove("part"); } else { o.insert("part".into(), json!(part)); } } None => { o.remove("for"); o.remove("part"); } }
    r
}
/// Whether hub-enforced budgets and limits are enabled (`limits.budgets`, default on).
fn budgets_on_settings(settings: &crate::ckpt::DiskMap) -> bool {
    let raw = settings.get(crate::agents::budget::ENABLED_KEY).map(|s| s.into_owned()).unwrap_or_default();
    crate::agents::budget::enabled(&raw)
}
fn budgets_on(w: &World) -> bool { budgets_on_settings(&w.settings) }

/// Whether a bot or the uberbot started the swarm (its routine pauses are the starter's, by policy: swarm_need::policy).
fn by_bot(w: &World, r: &Room) -> bool { !r.by.is_empty() && (w.run_bot(&r.by).is_some() || w.chat_is(&r.by) || w.triage_thread() == r.by) }
fn auto_key(room: &str) -> String { format!("room.auto.{room}") }
fn part_of(b: &Budget, part: &str) -> u64 { match part { "posts" => b.posts, "turns" => b.turns, "tokens" => b.tokens, _ => 0 } }
fn set_part(b: &mut Budget, part: &str, v: u64) { match part { "posts" => b.posts = v, "turns" => b.turns = v, "tokens" => b.tokens = v, _ => {} } }
/// The member posts held while the swarm was paused, since the swarm last resumed (oldest first): a resume delivers them (`released`).
/// A post after which the room ran again: the hub's resume, or the person's own post (it resumes a paused room: rpc.rs `post_k`).
fn resumes(e: &Value) -> bool { if e["guard"] == true { e["tags"].as_array().map_or(false, |t| t.iter().any(|x| x == "resume")) } else { gs(e, "from") == "you" && gs(e, "thread").is_empty() } }
fn held_since_resume(posts: &[Value]) -> Vec<Value> {
    let start = posts.iter().rposition(resumes).map_or(0, |i| i + 1);
    posts[start..].iter().filter(|e| e["guard"] != true && !gs(e, "held").is_empty() && gs(e, "held") != "backstop").cloned().collect()
}
/// The sign-in command a provider's CLI takes in a terminal (Sign in on a member that failed on its sign-in), when it has one.
fn signin_cmd(provider: &str) -> Option<&'static str> { match provider { "antigravity" | "agy" => Some("agy"), "grok" => Some("grok login"), "codex" => Some("codex login"), "claude" => Some("claude /login"), _ => None } }

/// What `guard_pause` leaves to its caller, after the world lock.
enum After { Nothing, Tell(String), Wake }

/// A file-lock claim to acquire after `bots.world` is released (never under `bots.world`: `inbox.claim` takes `agents.work_lock`,
/// while lock grants/leases under `agents.work_lock` deliver notices through the mailroom which takes `bots.world`).
pub(super) struct ClaimReq { thread: String, files: Vec<String>, mid: String, room_id: String, room_name: String, now: u64,
    /// the swarm's project folder here: what a member elsewhere's locks are named from
    root: String }

/// What `thread_launch` is asked for a member that is listed under `tid`.
fn launch_args(project: &str, prompt: &str, meta: &Value, title: &str, tid: &str, m: &Value) -> Value {
    let mut args = json!({"project":project,"prompt":prompt,"provider":gs(meta, "provider"),"model":gs(meta, "model"),"title":title,"subthread":false,"report":false,"_id":tid});
    if !gs(m, "account").is_empty() { args["account"] = m["account"].clone() } args
}
fn owe_launch(room: &str, tid: &str, by: &str, args: &Value, now: u64) -> Value { json!({"$":"SettingSet","key":first::key(first::LAUNCH, tid),"value":json!({"room":room,"by":by,"args":args}).to_string(),"at":now}) }

impl Bots {
    fn arc(&self) -> Option<Arc<Bots>> { self.swarm.me.get().and_then(Weak::upgrade) }
    pub(super) fn swarm_arc(&self) -> Option<Arc<Bots>> { self.arc() }
    pub(super) fn swarm_start(self: &Arc<Self>) { let _ = self.swarm.me.set(Arc::downgrade(self)); self.hub.register_rpc(Arc::new(SwarmRpc(self.clone())));
        self.hub.register_observer(Arc::new(xswarm::XOut(Arc::downgrade(self))));
        if tokio::runtime::Handle::try_current().is_ok() { let me = self.clone(); tokio::spawn(async move { me.x_names_load().await }); let me = Arc::downgrade(self); tokio::spawn(xswarm::x_watch(me)); } }
    /// the rooms a thread is a member of (cached for tool lists)
    pub fn member_of(&self, thread: &str) -> bool { self.swarm.members.read().unwrap().contains(thread) }

    /// The one way a member's post goes in (a thread's room_post, a bot's room_post and bot_send): the guards' verdict, the post with its tags,
    /// mentions and files, a pause when a guard fires, a claim's locks (returned as `ClaimReq` to run after `_tx` is dropped), a done's release, a synthesis's end.
    /// Caller holds `tx_lock()` and must NOT hold `bots.world`; every `world_read()` scope is dropped before any `.await`. `before`: a new room's RoomSet.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn member_post_unlocked(&self, now: u64, who: &Who, rr: &RoomRef, a: &Value, before: Vec<Value>) -> Result<(Value, Pending, Option<ClaimReq>), String> {
        let text = gs(a, "text").trim().to_string(); if text.is_empty() { return Err("a post needs text".into()) }
        let tags = gate::tags_of(&tags_arg(a));
        let (rec, budget, used, lim, mut v, clear_auto) = {
            let w = self.world_read().await;
            let rec = w.rooms.get(&rr.id).filter(|r| !r.deleted).cloned();
            if let Some(r) = &rec { if r.ended() { return Err(format!("the swarm #{} is over ({}): its members are not woken any more", r.name, r.state)) } }
            let posts: Vec<PostMeta> = w.room_meta.get(&rr.id).map(|q| q.iter().cloned().collect()).unwrap_or_default();
            let meta = PostMeta { id: String::new(), member: who.meta.clone(), tags: tags.clone(), text: text.chars().take(gate::TEXT).collect(), at: now, held: false };
            let on = budgets_on(&w);
            let budget = rec.as_ref().filter(|_| on).map(|r| r.budget).unwrap_or_default();
            let lim = gate::room_limits(rec.as_ref().filter(|r| r.swarm()).map_or(0, |r| r.members.len()), on);
            let used = xswarm::used_all(&w, &rr.id);
            let v = gate::verdict(&posts, &meta, rec.as_ref().map_or(false, Room::paused), who.hop, &budget, &used, &lim);
            let clear_auto = tags.iter().any(|t| t == "claim" || t == "done") && !w.setting(&auto_key(&rr.id), "").is_empty();
            (rec, budget, used, lim, v, clear_auto)
        };
        // a bot's swarm whose budget ran out is raised by policy (up to its cap) and the post goes on; past the cap it is the person's
        if v == Verdict::Pause("budget") { if let Some(r) = &rec { let next = Budget { posts: used.posts + 1, ..used }; if self.raise_by_policy_unlocked(r, &next, now).await { v = Verdict::Live } } }
        // work moving again: the idle pauses the policy resumed count from here
        if clear_auto { let _ = self.hub.commit(&json!({"$":"SettingSet","key":auto_key(&rr.id),"value":"","at":now})).await; }
        let held = match &v { Verdict::Refuse(m) => return Err(m.clone()), Verdict::Live => None, Verdict::Hold(w) | Verdict::Pause(w) => Some(*w) };
        let mut f = Map::new();
        if !tags.is_empty() { f.insert("tags".into(), json!(tags)); }
        if !gs(a, "reply").is_empty() { f.insert("reply".into(), json!(gs(a, "reply"))); }
        let files = if tags.iter().any(|t| t == "claim") { files_arg(a) } else { vec![] };
        if !files.is_empty() { f.insert("files".into(), json!(files)); }
        if !who.bot { f.insert("thread".into(), json!(who.thread)); }
        if let Some(h) = held { f.insert("held".into(), json!(h)); }
        let mid = if who.mid.is_empty() { self.id("p", now) } else { who.mid.clone() };
        let (post_evs, pending, ms, pause_plan, done_which, root) = {
            let w = self.world_read().await;
            let ms: Vec<String> = match &rec { Some(r) => mentioned_members(&w, r, &text).into_iter().filter(|m| m != &who.member).collect(), None => vec![] };
            if !ms.is_empty() { f.insert("mentions".into(), json!(ms)); }
            let (post_evs, pending) = self.post_plan(&w, now, &who.thread, &who.name, if who.bot { &who.member } else { "" }, rr, &text, who.hop, &mid, before, Heard { live: held.is_none(), fields: f });
            let pause_plan = if let (Verdict::Pause(why), Some(r)) = (&v, &rec) {
                let note = gate::pause_text(why, &lim);
                // a swarm across machines names whose post tripped the guard, and where that member runs ("critic@Desk")
                let note = if r.swarm() && !xswarm::links_of(r).is_empty() && !who.bot && !who.thread.is_empty() {
                    let mach = if farid::is(&who.thread) { self.x_machine(&farid::link(&who.thread)) } else { String::new() };
                    format!("{note} The post that tripped it is {}'s.", xswarm::label(&who.name, &mach)) } else { note };
                let part = if *why == "budget" { budget.hit(&Budget { posts: used.posts + 1, ..used }).unwrap_or("") } else { "" };
                let to = if r.swarm() && by_bot(&w, r) && need::policy(true, why, 0, 0, 0) == need::Policy::Starter { "starter" } else { "person" };
                let mut evs = vec![r.set_ev(now, |x| { x.state = "paused".into(); x.reason = (*why).into(); if x.ephemeral { x.closed = true } }), self.guard_post(&r.id, &note, &["pause"], true, now)];
                if r.swarm() { evs.push(need_ev(&r.id, &with_pause(&need_rec(&w, &r.id), Some((to, part))), now)) }
                Some((w.also(now, evs), r.swarm() && to == "starter", note, *why, r.ephemeral))
            } else { None };
            let done_which = if !who.bot && held.is_none() && tags.iter().any(|t| t == "done") {
                let mine: Vec<(String, Value)> = claims(&w, &rr.id).into_iter().filter(|(_, c)| c["thread"] == who.thread.as_str()).collect();
                let r = gs(a, "reply"); let m: Vec<_> = mine.iter().filter(|(p, _)| p == r).cloned().collect();
                if m.is_empty() { mine } else { m }
            } else { vec![] };
            let root = rec.as_ref().and_then(|r| w.projects.get(&r.project)).filter(|p| !p.2).map(|p| p.1.clone()).unwrap_or_default();
            (post_evs, pending, ms, pause_plan, done_which, root)
        };
        self.hub.commit_many(&post_evs).await.map_err(|e| format!("{e:#}"))?;
        let mut ans = json!({"ok":true,"room":rr.id,"post":mid});
        if !ms.is_empty() { ans["mentioned"] = json!(ms) }
        if let Some((pause_evs, tell, note, why, eph)) = pause_plan {
            self.hub.commit_many(&pause_evs).await.map_err(|e| format!("{e:#}"))?;
            if tell { if let Some(r) = &rec { self.tell_starter_spawn(r, &note, now) } }
            ans["held"] = json!(true); ans["paused"] = json!(why); ans["note"] = json!(format!("{note} Your post is on the board for the person; don't send it again or anywhere else."));
            if eph { ans["closed"] = json!(true) }
        } else if let Some(h) = held { ans["held"] = json!(true); ans["note"] = json!(match h { "paused" => "held: the room is paused, so nobody was woken. Your post is on the board for the person; don't send it again or anywhere else.", _ => "held: this conversation is too deep, so nobody was woken. Your post is on the board for the person; don't send it again or anywhere else." }) }
        // a claim's locks (a thread's, acquired after `_tx` is dropped), a done's release, a synthesis's end
        let mut claim = None;
        if !who.bot && held.is_none() {
            if !files.is_empty() {
                claim = Some(ClaimReq { thread: who.thread.clone(), files, mid, room_id: rr.id.clone(), room_name: rr.name.clone(), now, root });
            }
            if !done_which.is_empty() {
                ans["released"] = json!(done_which.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>());
                self.release_later(done_which, now);
            }
            if tags.iter().any(|t| t == "synthesis") { if let Some(r) = &rec { if r.swarm() { self.end_unlocked(r, "done", &text, &who.name, now).await; ans["note"] = json!("synthesis posted: the swarm is done, and its starter hears the synthesis") } } }
        }
        Ok((ans, pending, claim))
    }
    /// Acquires a claim's file locks after `bots.world` has been dropped, records the claim state, and attaches it to the `room_post` reply.
    pub(super) async fn finish_claim(&self, ans: &mut Value, req: ClaimReq) {
        // a member on another machine (bots/xswarm.rs): its locks are taken here, the swarm's home, as it: one arbiter for every machine
        let note = format!("claim {} in #{}", req.mid, req.room_name);
        let got = if crate::net::far::is(&req.thread) { self.inbox.claim_far(&req.thread, &req.root, req.files.clone(), note).await } else { self.inbox.claim(&req.thread, req.files.clone(), note).await };
        let holders: HashMap<String, String> = { let w = self.world_read().await; got.iter().filter(|g| !g.2 && !g.3.is_empty()).map(|g| { let m = format!("{THREAD}{}", g.3);
            let nm = if w.room(&req.room_id).map_or(false, |r| r.members.contains(&m)) { xswarm::label(&member_name(&w, &req.room_id, &m), &if crate::net::far::is(&g.3) { self.x_machine(&crate::net::far::link(&g.3)) } else { String::new() }) } else { g.3.clone() }; (g.3.clone(), nm) }).collect() };
        let waiting: Vec<String> = got.iter().filter(|g| !g.2).map(|g| format!("{} (held by {})", g.1, if g.3.is_empty() { "another thread".into() } else { holders.get(&g.3).cloned().unwrap_or_else(|| g.3.clone()) })).collect();
        let rec_v = json!({"thread":req.thread,"files":req.files,"locks":got.iter().map(|g| g.0.clone()).collect::<Vec<_>>(),"state":if waiting.is_empty() { "held" } else { "waiting" }});
        let _ = self.hub.commit(&json!({"$":"SettingSet","key":claim_key(&req.room_id, &req.mid),"value":rec_v.to_string(),"at":req.now})).await;
        ans["claim"] = rec_v;
        self.x_claims_fix(&req.room_id).await; // (a lock that passed between the take and the record)
        if !waiting.is_empty() { ans["note"] = json!(format!("claimed, but {} {} claimed by another thread: don't edit {} until the lock message says it is yours.", waiting.join(", "), if waiting.len() == 1 { "is" } else { "are" }, if waiting.len() == 1 { "it" } else { "them" })) }
    }
    pub(super) async fn swarm_end_person_unlocked(&self, r: &Room, text: &str, now: u64) { self.end_unlocked(r, "done", text, "you", now).await }
    pub(super) fn guard_post_ev(&self, room: &str, text: &str, now: u64) -> Value { self.guard_post(room, text, &[], true, now) }
    fn guard_post(&self, room: &str, text: &str, tags: &[&str], held: bool, now: u64) -> Value {
        let mut e = json!({"$":"RoomPosted","id":self.id("p", now),"room":room,"from":"hub","text":text,"hop":0,"guard":true,"at":now});
        if !tags.is_empty() { e["tags"] = json!(tags) } if held { e["held"] = json!("guard") } e
    }
    /// let claims go: their locks, then their records (`_key`)
    /// The project is removed: its swarms stop as the person's Stop stops them (one that runs on another machine is that machine's).
    pub(super) async fn swarms_stop(&self, project: &str) {
        let _tx = self.tx_lock().await; let now = now_s();
        let rooms: Vec<Room> = { let w = self.world_read().await; w.rooms.values().filter(|r| !r.deleted && r.swarm() && !r.ended() && r.project == project && xswarm::home_of(&w, &r.id).is_none()).cloned().collect() };
        for r in rooms { self.end_unlocked(&r, "stopped", "", "you", now).await }
    }
    async fn release(&self, which: &[(String, Value)], now: u64) {
        // the records first: a lock that goes while its claim is still on record reads as a claim whose lock was lost (`x_claims_fix`: "lapsed")
        let evs: Vec<Value> = which.iter().filter_map(|(_, c)| c.get("_key").and_then(Value::as_str)).map(|k| json!({"$":"SettingSet","key":k,"value":"","at":now})).collect();
        if !evs.is_empty() { let _ = self.hub.commit_many(&evs).await; }
        for (_, c) in which {
            let locks: Vec<String> = c["locks"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
            self.inbox.unclaim(gs(c, "thread"), locks).await;
        }
    }
    /// `release` once the caller's world lock is let go: a released lock is granted to the thread waiting for it, and that delivery takes the
    /// world lock (a release under it hung the hub: a synthesis while a peer's claim of the same file waited)
    fn release_later(&self, which: Vec<(String, Value)>, now: u64) {
        if which.is_empty() { return }
        let Some(me) = self.arc() else { return };
        tokio::spawn(async move { me.release(&which, now).await });
    }
    /// End a swarm (done with a synthesis, or stopped): its state, every claim let go, the members told (no turn started), the starter told.
    /// Caller holds `tx_lock()` and must NOT hold `bots.world`.
    async fn end_unlocked(&self, r: &Room, state: &str, synthesis: &str, by_name: &str, now: u64) {
        let (all, evs) = {
            let w = self.world_read().await;
            let all = claims(&w, &r.id);
            let evs = w.also(now, vec![r.set_ev(now, |x| { x.state = state.into(); x.reason = String::new() }), self.guard_post(&r.id, if state == "done" { "The swarm is done." } else { "The swarm was stopped." }, &[], true, now)]);
            (all, evs)
        };
        let _ = self.hub.commit_many(&evs).await;
        self.release_later(all, now);
        let note = if state == "done" { format!("[#{}] The swarm is done: {by_name} posted the synthesis. Nothing more is needed from you here.\n\n{synthesis}", r.name) } else { format!("[#{}] The swarm was stopped. Nothing more is needed from you here; let go of anything you claimed.", r.name) };
        let me = self.arc(); let (members, by, name, id) = (r.threads().into_iter().filter(|t| !crate::net::far::is(t)).collect::<Vec<_>>(), r.by.clone(), r.name.clone(), r.id.clone()); // (a member elsewhere is told by its own machine, from the sync)
        let room = r.clone(); let syn = synthesis.to_string(); let state = state.to_string(); let by_name = by_name.to_string();
        // after the world lock is let go: a delivery may go through the mailroom, which takes it
        tokio::spawn(async move { let Some(b) = me else { return };
            // the starter hears its swarm's end as its starter (below), so not twice when it is a member too; the one that posted the synthesis knows it
            let wrote_it = state == "done" && members.contains(&by) && { let w = b.world_read().await; member_name(&w, &id, &format!("{THREAD}{by}")) == by_name };
            let hears = !wrote_it && b.starter_hears(&room).await;
            for th in members { if hears && th == by { continue } let _ = b.inbox_note(&th, &format!("room:{id}:end"), &note).await; }
            // For a person or the uberbot, file one room result with the owner.
            // An ordinary starter still needs the full synthesis to continue its work.
            if state == "done" {
                let owner = {
                    let w = b.world_read().await;
                    (by.is_empty() || w.chat_is(&by)).then(|| w.uber_bot()).filter(|bot| w.triage_owner(bot))
                };
                if let Some(bot) = owner {
                    let o = super::mail::Origin::new(&format!("room:{id}"), "launch", &id);
                    let text = format!("**{name}** — swarm complete\n{syn}");
                    let tx = b.tx_lock().await;
                    if let Err(e) = b.file_operational_tx(&tx, now, &o, &format!("bot:{bot}"), &text, &format!("t:room:{id}:end"), "fyi", vec![]).await {
                        eprintln!("swarm: could not file synthesis: {e}");
                    }
                    return;
                }
            }
            if hears {
                let text = if state == "done" { format!("[Backplane] Swarm \"{name}\" (room {id}) is done. Its synthesis, by {by_name}:\n\n{syn}") } else { format!("[Backplane] Swarm \"{name}\" (room {id}) was stopped, with no synthesis.") };
                let msg = format!("t:room:{id}:end"); let _ = b.inbox_deliver_raw(&by, &msg, &text, Some((format!("room:{id}"), "launch".into(), id.clone()))).await;
            }
        });
    }

    // ---- delivery: a member thread hears the board at most once a batch window, at once for the person or a mention ----
    pub(super) async fn give_later(&self, room: &str, threads: &[String], urgent: &[String], now: u64) {
        let Some(me) = self.arc() else { return };
        let clock = self.swarm.clock(room);
        let mut clock = clock.lock().await;
        let urgent: HashSet<_> = urgent.iter().collect();
        let mut ready = Vec::new();
        let mut timers: HashSet<_> = clock.due.values().copied().collect();
        for th in threads {
            if farid::is(th) { continue } // its own machine gives it the board
            let at = gate::due(clock.last.get(th).copied().unwrap_or(0), now, urgent.contains(th), &LIMITS);
            if at <= now {
                clock.due.remove(th);
                ready.push(th.clone());
            } else {
                clock.due.insert(th.clone(), at);
                if !timers.insert(at) { continue }
                let (b, room) = (Arc::downgrade(&me), room.to_owned());
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(at - now)).await;
                    if let Some(b) = b.upgrade() { b.give_due(&room, at).await }
                });
            }
        }
        self.give_ready(room, clock, ready).await;
    }

    /// A mention may have superseded a timer. Never drain a later window with a stale timer.
    pub(super) async fn give_due(&self, room: &str, at: u64) {
        let clock = self.swarm.clock(room);
        let mut clock = clock.lock().await;
        let mut ready = Vec::new();
        clock.due.retain(|th, due| {
            if *due > at { return true }
            ready.push(th.clone());
            false
        });
        self.give_ready(room, clock, ready).await;
    }

    /// Serialize reading and advancing this room's watermarks, never the inbox deliveries.
    async fn give_ready(&self, room: &str, mut clock: tokio::sync::MutexGuard<'_, RoomClock>, ready: Vec<String>) {
        if ready.is_empty() { return }
        let (r, lines, settings, valid_ready) = {
            let w = self.world_read().await;
            let Some(r) = w.room(room).filter(|r| !r.ended()) else { return };
            let members: HashSet<_> = r.members.iter().collect();
            // (one still joining keeps its unread cursor: `onboard` gives it the board after its brief)
            let joining = self.swarm.joining.lock().unwrap_or_else(|e| e.into_inner());
            let valid_ready: Vec<String> = ready.into_iter().filter(|th| members.contains(&format!("{THREAD}{th}")) && (joining.is_empty() || !joining.contains(&(room.to_owned(), th.clone())))).collect();
            drop(joining);
            if valid_ready.is_empty() { return }
            (r.clone(), w.room_lines.get(room).cloned().unwrap_or_default(), w.settings.clone(), valid_ready)
        };
        let mut recipients = Vec::with_capacity(valid_ready.len());
        for th in valid_ready {
            let member = format!("{THREAD}{th}");
            let hk = format!("room.heard.{room}.{member}");
            let mut since = settings.get(&hk).map(|v| v.into_owned()).unwrap_or_default();
            if since.is_empty() {
                since = settings.get(&format!("room.joined.{room}.{member}")).map(|v| v.into_owned()).unwrap_or_default();
            }
            recipients.push((th, hk, since));
        }
        // Copy only shared references under the release lock. Building notes for a large
        // room must not block other rooms. A peer still starting keeps its unread cursor.
        let batches = {
            let released = self.swarm.released.lock().unwrap();
            recipients.into_iter().map(|(th, hk, since)| {
                let key = (room.to_owned(), th);
                let held = released.get(&key).cloned().unwrap_or_default();
                (key, hk, since, held)
            }).collect::<Vec<_>>()
        };
        let any_held = batches.iter().any(|(_, _, _, held)| !held.is_empty());
        let events = if lines.is_empty() {
            if !any_held { return }
            Vec::new()
        } else {
            let newest = self.read_room_events_async(&lines, 1, "").await;
            let newest_id = newest.last().map(|(_, e)| gs(e, "id").to_string()).unwrap_or_default();
            let all_caught_up = !newest_id.is_empty() && batches.iter().all(|(_, _, since, _)| since == &newest_id);
            if all_caught_up {
                if !any_held { return }
                newest
            } else {
                let any_empty_since = batches.iter().any(|(_, _, since, _)| since.is_empty());
                if any_empty_since {
                    self.read_room_events_async(&lines, 200, "").await
                } else {
                    let targets: HashSet<String> = batches.iter().map(|(_, _, since, _)| since.clone()).collect();
                    self.read_room_events_until_async(&lines, 200, &targets).await
                }
            }
        };
        let positions: HashMap<_, _> = events.iter().enumerate().map(|(i, (_, e))| (gs(e, "id"), i + 1)).collect();
        let now = now_s();
        let mut ready_notes = Vec::new();
        for (key, hk, since, held) in batches {
            let start = positions.get(since.as_str()).copied().unwrap_or(0);
            let mut posts: Vec<&Value> = held.iter().map(Arc::as_ref).collect();
            posts.extend(events[start..].iter().map(|(_, e)| e.as_ref())
                .filter(|p| gs(p, "thread") != key.1 && gs(p, "held").is_empty()));
            let Some(last) = posts.last() else { continue };
            // Released posts can predate the watermark. Only advance it for live posts.
            let mark = (posts.len() > held.len()).then(|| json!({"$":"SettingSet","key":hk,"value":last["id"],"at":now}));
            let person = posts.iter().any(|p| gs(p, "from") == "you" && p["guard"] != true);
            let id = format!("room:{room}:{}", gs(last, "id"));
            let mut note = batch_note(&r, &posts);
            // Keep trailers after the closing instructions, outside the text clipping budget.
            for post in posts { crate::files::room_images::append(&mut note, &self.hub.cfg.home, &r.id, &post["attachments"]); }
            ready_notes.push((mark, key, held.len(), person, id, note));
        }
        if ready_notes.is_empty() { return }
        let local_threads: Vec<String> = ready_notes.iter().map(|(_, key, ..)| key.1.clone()).collect();
        let infos = self.inbox.info_many(&local_threads).await;
        let mut marks = Vec::new();
        let mut notes = Vec::new();
        for (mark, key, held_len, person, id, note) in ready_notes {
            let Some(info) = infos.get(&key.1).filter(|i| !i.gone) else { continue };
            let defer = !person && info.turn == "running" && info.provider != "claude";
            marks.extend(mark);
            notes.push((key, held_len, defer, id, note));
        }
        if !marks.is_empty() && self.hub.commit_many(&marks).await.is_err() { return }
        {
            let mut released = self.swarm.released.lock().unwrap();
            for (key, held, ..) in &notes {
                clock.last.insert(key.1.clone(), now);
                if *held > 0 {
                    if let Some(q) = released.get_mut(key) {
                        q.drain(..*held);
                        if q.is_empty() { released.remove(key); }
                    }
                }
            }
        }
        drop(clock);
        futures_util::future::join_all(notes.into_iter().map(|((_, th), _, defer, id, note)| async move {
            // Only the person's word steers a running non-Claude turn. Peer posts ride the next tool result or turn end.
            if defer {
                let _ = self.inbox_defer(&th, &id, &note).await;
            } else {
                let _ = self.inbox_ride(&th, &id, &note).await;
            }
        })).await;
    }
    /// The minute tick: a member that has posts it never heard (a restart cut its timer) is given them; a member whose turn failed has its cause read (a sign-in is
    /// the person's: its row says so, and the member goes on by itself once the sign-in works again); an active swarm whose members are all idle for
    /// `LIMITS.idle`, or whose turns or tokens are used up, pauses, as the policy has it (`guard_pause`).
    pub async fn swarm_tick(&self, now: u64) {
        if let Some(me) = self.arc() { me.x_tick(now).await }
        let (settings, active_rooms): (crate::ckpt::DiskMap, Vec<Room>) = {
            let w = self.world_read().await;
            (w.settings.clone(), w.rooms.values().filter(|r| !r.deleted && r.swarm() && !r.ended()).cloned().collect())
        };
        let rooms: Vec<(Room, Option<String>)> = active_rooms.into_iter()
            .map(|r| { let h = xswarm::home_of_settings(&settings, &r.id); (r, h) })
            .collect();
        let mut all_threads: Vec<String> = Vec::new();
        let mut seen_threads: HashSet<String> = HashSet::new();
        for (r, _) in &rooms {
            for th in r.threads() {
                if seen_threads.insert(th.clone()) { all_threads.push(th); }
            }
        }
        let info_map = if all_threads.is_empty() { HashMap::new() } else { self.x_info_many(&all_threads).await };
        for (r, home) in rooms {
            let mut all_idle = true; let mut infos = vec![]; let mut away: Vec<(String, u64)> = vec![];
            for th in r.threads() {
                let info = info_map.get(&th).cloned();
                // a member on another machine: one whose machine does not answer is not known to be idle, so it holds the idle guard back, but only as long as the
                // guard itself waits (a machine gone for good must not keep a swarm of idle members open); one not yet reported (a restart) is not idle either
                let reach = self.x_member_reach(home.as_deref(), &th, now);
                if !reach.up() { if now.saturating_sub(reach.since()) < LIMITS.idle { all_idle = false } away.push((th.clone(), reach.since())) }
                else if farid::is(&th) && info.is_none() { all_idle = false }
                else if info.as_ref().map_or(false, |i| matches!(i.word(), "working" | "monitoring" | "waiting")) { all_idle = false }
                infos.push((th.clone(), info));
            }
            if !r.paused() { self.give_later(&r.id, &r.threads(), &[], now).await }
            if home.is_some() { continue } // a copy of another machine's swarm: its home runs the guards (bots/xswarm.rs)
            self.members_failed(&r, &infos, now).await;
            if r.paused() {
                let _tx = self.tx_lock().await;
                let stale_snap = {
                    let w = self.world_read().await;
                    let Some(cur) = w.room(&r.id).cloned() else { continue };
                    if cur.paused() && !cur.ended() && all_idle && now.saturating_sub(cur.last) >= crate::sidebar::SWARM_STALE {
                        Some((cur, w.settings.clone()))
                    } else { None }
                };
                if let Some((cur, cur_settings)) = stale_snap {
                    // Read DiskMap (`claims`, `need_rec`) OFF `bots.world`.
                    let all_claims = claims_from_settings(&cur_settings, &cur.id);
                    let need_v = need_rec_settings(&cur_settings, &cur.id);
                    let base_evs = vec![
                        cur.set_ev(now, |x| { x.state = "stopped".into(); x.reason = "idle".into() }),
                        need_ev(&cur.id, &with_pause(&need_v, None), now),
                        self.guard_post(&cur.id, "Idle for 24 hours: swarm ended automatically.", &[], true, now),
                    ];
                    let evs = {
                        let w = self.world_read().await;
                        w.also(now, base_evs)
                    };
                    if self.hub.commit_many(&evs).await.is_ok() {
                        drop(_tx);
                        self.release_later(all_claims, now);
                    }
                }
                continue
            }
            let _tx = self.tx_lock().await;
            let (cur, room_used, cur_settings) = {
                let w = self.world_read().await;
                let Some(cur) = w.room(&r.id).cloned() else { continue };
                if cur.paused() { continue }
                (cur, w.room_used.get(&r.id).copied().unwrap_or_default(), w.settings.clone())
            };
            // Evaluate `DiskMap`-backed budget usage & budget toggle OFF `bots.world`.
            let used = xswarm::used_all_with_settings(room_used, &cur_settings, &cur.id);
            let why = if budgets_on_settings(&cur_settings) && cur.budget.hit(&used).is_some() {
                Some("budget")
            } else if all_idle && now.saturating_sub(cur.last) >= LIMITS.idle && self.swarm.clock(&cur.id).try_lock().is_ok_and(|clock| clock.due.is_empty()) {
                Some("idle")
            } else {
                None
            };
            if let Some(why) = why {
                // the idle pause names the members it could not ask: "critic@Desk (Desk out of reach for 12 minutes)"
                let extra = if why == "idle" && !away.is_empty() {
                    format!(" Out of reach: {}.", away.iter().map(|(th, since)| {
                        let mach = self.x_machine(&farid::link(th));
                        format!("{} ({mach} out of reach for {})", xswarm::label(&member_name_from_settings(&cur_settings, &cur.id, &format!("{THREAD}{th}")), &mach), xswarm::away_for(now.saturating_sub(*since)))
                    }).collect::<Vec<_>>().join(", "))
                } else { String::new() };
                let after = self.guard_pause_unlocked(&cur, why, &used, &extra, now).await;
                drop(_tx);
                match after { After::Tell(n) => self.tell_starter_now(&cur, &n, now).await, After::Wake => { let ths = cur.threads(); self.give_later(&cur.id, &ths, &ths, now).await } After::Nothing => {} }
            }
        }
    }
    /// A guard's pause of a swarm (idle, budget: the tick's), as `swarm_need::policy` has it: a bot's swarm is resumed or raised at once (up to the cap), or
    /// left paused for its starter; the person's (and money past the cap) is theirs, with its line in Needs you. The starter hears of every pause left standing.
    /// Caller holds `tx_lock()` and must NOT hold `bots.world`.
    async fn guard_pause_unlocked(&self, r: &Room, why: &str, used: &Budget, extra: &str, now: u64) -> After {
        enum Plan { Raise, Resume(Vec<Value>, Vec<usize>), Pause(Vec<Value>, String) }
        let (bot, cur_settings) = {
            let w = self.world_read().await;
            (by_bot(&w, r), w.settings.clone())
        };
        // Read DiskMap (`auto_key`, `need_rec`) OFF `bots.world`.
        let part = if why == "budget" { r.budget.hit(used).unwrap_or("") } else { "" };
        let auto = cur_settings.get(&auto_key(&r.id)).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        let pol = need::policy(bot, why, auto, part_of(&r.budget, part), part_of(&gate::SWARM_BUDGET, part));
        let plan = match pol {
            need::Policy::Raise(_) => Plan::Raise,
            need::Policy::Resume => {
                let text = format!("Every member was idle for {} minutes: the hub woke them ({} of {}). Carry on from the board, or post a synthesis if the goal is met.", LIMITS.idle / 60, auto + 1, need::AUTO_RESUMES);
                let base_evs = vec![self.guard_post(&r.id, &text, &["resume"], false, now), json!({"$":"SettingSet","key":auto_key(&r.id),"value":(auto + 1).to_string(),"at":now})];
                let (evs, lines) = {
                    let w = self.world_read().await;
                    (w.also(now, base_evs), w.room_lines.get(&r.id).cloned().unwrap_or_default())
                };
                Plan::Resume(evs, lines)
            }
            need::Policy::Starter | need::Policy::Person => {
                let note = format!("{}{extra}", gate::pause_text(why, &LIMITS));
                let to = if pol == need::Policy::Starter { "starter" } else { "person" };
                let need_v = need_rec_settings(&cur_settings, &r.id);
                let base_evs = vec![r.set_ev(now, |x| { x.state = "paused".into(); x.reason = why.into() }), self.guard_post(&r.id, &note, &["pause"], true, now), need_ev(&r.id, &with_pause(&need_v, Some((to, part))), now)];
                let evs = {
                    let w = self.world_read().await;
                    w.also(now, base_evs)
                };
                Plan::Pause(evs, note)
            }
        };
        match plan {
            Plan::Raise => { self.raise_by_policy_unlocked(r, used, now).await; After::Nothing }
            Plan::Resume(evs, lines) => {
                self.release_held_lines(r, &lines);
                if self.hub.commit_many(&evs).await.is_err() { return After::Nothing }
                After::Wake
            }
            Plan::Pause(evs, note) => {
                if self.hub.commit_many(&evs).await.is_ok() { After::Tell(note) } else { After::Nothing }
            }
        }
    }
    /// A bot's swarm whose budget part `used` reached: raised by policy (half again, up to `RAISE_CAP` times the default), said on the board and to the starter.
    /// False: not a bot's swarm, or the cap is reached (money: the person's). Caller holds `tx_lock()` and must NOT hold `bots.world`.
    async fn raise_by_policy_unlocked(&self, r: &Room, used: &Budget, now: u64) -> bool {
        let plan = {
            let w = self.world_read().await;
            if !r.swarm() || !by_bot(&w, r) { return false }
            let Some(part) = r.budget.hit(used) else { return false };
            let need::Policy::Raise(to) = need::policy(true, "budget", 0, part_of(&r.budget, part), part_of(&gate::SWARM_BUDGET, part)) else { return false };
            let from = part_of(&r.budget, part);
            let text = format!("The budget's {part} ran out at {from}: raised by policy to {to} (at most {} without the person).", part_of(&gate::SWARM_BUDGET, part) * need::RAISE_CAP);
            let evs = w.also(now, vec![r.set_ev(now, |x| set_part(&mut x.budget, part, to)), self.guard_post(&r.id, &text, &[], false, now)]);
            (evs, text)
        };
        if self.hub.commit_many(&plan.0).await.is_err() { return false }
        self.inbox_note_starter_spawn(r, &format!("[Backplane] Swarm \"{}\" (room {}): {}", r.name, r.id, plan.1), now);
        true
    }
    /// The starter (`starter_hears`) hears a pause its guards left standing, with what resolves it.
    async fn tell_starter_now(&self, r: &Room, note: &str, now: u64) {
        if !self.starter_hears(r).await { return }
        // Keep waking the starter. Only a plain idle guard is transient
        // in recall. An unreachable peer or a budget pause still matters.
        let kind = if note == gate::pause_text("idle", &LIMITS) { "pause:idle" } else { "pause" };
        let _ = self.inbox_deliver_raw(&r.by, &format!("t:room:{}:{kind}:{now}", r.id), &format!("[Backplane] Swarm \"{}\" (room {}) paused itself: {note} swarm_control resumes it, raises its budget or stops it.", r.name, r.id), Some((format!("room:{}", r.id), "launch".into(), r.id.clone()))).await;
    }
    fn tell_starter_spawn(&self, r: &Room, note: &str, now: u64) {
        if r.by.is_empty() { return }
        let note = note.to_string();
        let Some(me) = self.arc() else { return };
        let r = r.clone();
        tokio::spawn(async move { me.tell_starter_now(&r, &note, now).await });
    }
    fn inbox_note_starter_spawn(&self, r: &Room, text: &str, now: u64) {
        if r.by.is_empty() { return }
        let Some(me) = self.arc() else { return }; let (r, by, id, text) = (r.clone(), r.by.clone(), r.id.clone(), text.to_string());
        tokio::spawn(async move { if !me.starter_hears(&r).await { return } let _ = me.inbox_note(&by, &format!("room:{id}:policy:{now}"), &text).await; });
    }
    /// What any resume of a paused swarm does besides its RoomSet (`swarm_control` resume and raise, the person's post: rpc.rs `post_k`): the posts held while it was
    /// paused are released to the members, the pause's facts go, and the person's own resume starts the policy's count again. Before the commit.
    pub(super) fn resume_facts(&self, w: &World, r: &Room, person: bool, now: u64) -> Vec<Value> {
        if !r.swarm() { return vec![] }
        self.release_held(w, r);
        let mut ev = vec![need_ev(&r.id, &with_pause(&need_rec(w, &r.id), None), now)];
        if person || !by_bot(w, r) { ev.push(json!({"$":"SettingSet","key":auto_key(&r.id),"value":"","at":now})) }
        ev
    }
    /// The posts held while the swarm was paused go to every member with its next batch (none is held for good: #4 of the Nov 20 swarm review).
    pub(super) fn release_held(&self, w: &World, r: &Room) {
        let lines = w.room_lines.get(&r.id).cloned().unwrap_or_default();
        self.release_held_lines(r, &lines);
    }
    fn release_held_lines(&self, r: &Room, lines: &[usize]) {
        let posts: Vec<Value> = self.read_room_events(lines, 200, "").into_iter().map(|(_, e)| (*e).clone()).collect();
        let held: Vec<_> = held_since_resume(&posts).into_iter().map(Arc::new).collect(); // (called before the resume is committed: what was held since the last one)
        if held.is_empty() { return }
        let mut m = self.swarm.released.lock().unwrap();
        // (each post once: a resume whose commit failed, then the next one, queues the same posts again)
        for th in r.threads() { let q = m.entry((r.id.clone(), th.clone())).or_default(); for e in held.iter().filter(|e| gs(e, "thread") != th) { if !q.iter().any(|x| x["id"] == e["id"]) { q.push(e.clone()) } } }
        m.retain(|_, q| !q.is_empty());
    }
    /// The members whose turn failed: the cause read once (a sign-in or account problem is the person's: `swarm_need::signin_cause`) and kept in the need facts,
    /// the member told on its own thread; one that works again leaves them, and one whose sign-in works again goes on by itself.
    async fn members_failed(&self, r: &Room, infos: &[(String, Option<ThreadInfo>)], now: u64) {
        let mut alerts: HashMap<String, bool> = HashMap::new();
        for (_, i) in infos.iter().filter_map(|(t, i)| i.as_ref().filter(|i| i.turn == "failed").map(|i| (t, i))) { if !alerts.contains_key(&i.provider) {
            let on = !self.hub.setting(&crate::settings::accounts_hub::alert_key(&i.provider)).await.unwrap_or_default().is_empty(); alerts.insert(i.provider.clone(), on); } }
        let _tx = self.tx_lock().await;
        let (evs, back) = {
            let w = self.world_read().await; let rec = need_rec(&w, &r.id);
            let old: Vec<Value> = rec["failed"].as_array().cloned().unwrap_or_default();
            let mut failed: Vec<Value> = vec![]; let mut evs = vec![]; let mut back: Vec<(String, String)> = vec![];
            for (th, info) in infos {
                let Some(i) = info else { continue };
                let prev = old.iter().find(|f| f["thread"] == th.as_str()).cloned();
                if i.turn != "failed" { continue } // working again (or idle after a turn that went well): it leaves the facts
                let cause = if need::signin_cause(&i.why) { "sign-in" } else { "other" };
                match prev {
                    Some(p) if p["cause"] == cause => {
                        // a sign-in fixed since: the member goes on by itself
                        if cause == "sign-in" && !farid::is(th) && self.signin_back(alerts.get(&i.provider).copied().unwrap_or(false), &i.provider, &p) { back.push((th.clone(), i.provider.clone())); continue }
                        failed.push(p)
                    }
                    _ => {
                        let alert = alerts.get(&i.provider).copied().unwrap_or(false);
                        failed.push(json!({"thread":th,"provider":i.provider,"cause":cause,"say":need::short(&i.why),"at":now,"alert":alert}));
                        if cause == "sign-in" { let p = need::provider_say(&i.provider);
                            evs.push(json!({"$":"ActivityLogged","thread":th,"act":format!("swarm-signin:{}:{now}", r.id),"tone":"warn","kind":"swarm","summary":format!("{p} sign-in expired: this swarm member cannot start a turn. Sign in to {p} (the swarm's row in Needs you has the button); it goes on by itself once the sign-in works."),"at":now})); }
                    }
                }
            }
            // written only when the list changed (an unchanged one, empty or not, writes nothing: no event a minute per swarm)
            if failed != old { let mut next = rec.clone(); next["failed"] = json!(failed); evs.push(need_ev(&r.id, &next, now)) }
            for (th, prov) in &back { let nm = member_meta(&w, &r.id, &format!("{THREAD}{th}"))["name"].as_str().unwrap_or("peer").to_string();
                evs.push(self.guard_post(&r.id, &format!("{nm} is back: its {} sign-in works again.", need::provider_say(prov)), &[], false, now)); }
            if evs.is_empty() { return }
            (w.also(now, evs), back)
        };
        if self.hub.commit_many(&evs).await.is_err() { return }
        drop(_tx);
        for (th, prov) in back { let _ = self.inbox_ride(&th, &format!("room:{}:signin:{now}", r.id), &format!("[#{}] The {} sign-in works again: carry on from the board (room_read {{room: \"{}\"}}).", r.name, need::provider_say(&prov), r.id)).await; }
    }
    /// Whether a member's provider sign-in works again since it failed (`f`: its failed record): Antigravity's token file was written after the failure (a sign-in
    /// or a refresh; agy keeps it in `~/.gemini/antigravity-cli/antigravity-oauth-token`, its keyring store leaves the file's metadata written too), or the hub's own expired-sign-in record of a Claude or Codex account, there when it failed, is gone.
    fn signin_back(&self, alert_now: bool, provider: &str, f: &Value) -> bool {
        let at = f["at"].as_u64().unwrap_or(0);
        match provider {
            "antigravity" | "agy" => { let home = std::path::PathBuf::from(crate::plat::dirs::home_or_empty());
                std::fs::metadata(home.join(".gemini/antigravity-cli/antigravity-oauth-token")).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(false, |d| d.as_secs() > at) }
            _ => f["alert"] == true && !alert_now,
        }
    }

    // ---- the tools a member thread (and any thread, for swarm_create) calls ----
    pub async fn thread_tool(self: &Arc<Self>, thread: &str, name: &str, a: &Value) -> Res {
        match name {
            "room_post" => {
                let _tx = self.tx_lock().await;
                let (who, rr) = {
                    let w = self.world_read().await;
                    let Some(r) = thread_room(&w, thread, gs(a, "room")).cloned() else { return fail("no such room of yours (room_read lists the rooms you are in)") };
                    if r.closed { return fail(&format!("#{} is closed", r.name)) }
                    // a swarm whose home is another machine: the post is asked of its home, the one place it is ordered, guarded and its claim granted
                    if let Some(link) = xswarm::home_of(&w, &r.id) { let rid = r.id.clone(); drop(w); drop(_tx); return self.x_post_send(thread, &rid, &link, a).await }
                    let member = format!("{THREAD}{thread}");
                    let nm = member_meta(&w, &r.id, &member)["name"].as_str().unwrap_or("peer").to_string();
                    let who = Who { member: member.clone(), meta: member, name: nm, thread: thread.into(), hop: 1, bot: false, mid: String::new() };
                    let rr = RoomRef { id: r.id.clone(), name: r.name.clone(), members: r.members.clone() };
                    (who, rr)
                };
                match self.member_post_unlocked(now_s(), &who, &rr, a, vec![]).await {
                    Ok((mut ans, p, claim)) => {
                        drop(_tx);
                        if let Some(c) = claim { self.finish_claim(&mut ans, c).await; }
                        self.post_finish(p, 1).await;
                        (true, ans)
                    }
                    Err(e) => fail(&e),
                }
            }
            "room_read" => { let w = self.world_read().await; let mine: Vec<Room> = w.rooms.values().filter(|r| !r.deleted && r.members.iter().any(|m| m == &format!("{THREAD}{thread}"))).cloned().collect();
                let room = gs(a, "room");
                if room.is_empty() && mine.len() != 1 { return (true, json!({"rooms":mine.iter().map(|r| json!({"id":r.id,"name":r.name,"kind":r.kind,"state":r.state})).collect::<Vec<_>>(),"note":"name a room to read it"})) }
                let Some(r) = (if room.is_empty() { mine.first() } else { mine.iter().find(|r| r.id == room || r.name.eq_ignore_ascii_case(room)) }).cloned() else { return fail("no such room of yours") };
                drop(w); let lim = a.get("limit").and_then(Value::as_u64).unwrap_or(40).clamp(1, 200) as usize;
                (true, self.board(&r.id, gs(a, "since"), lim, true).await.unwrap_or(Value::Null)) }
            "swarm_create" => self.swarm_create(thread, a).await,
            "swarm_control" => self.swarm_control(thread, a).await,
            _ => fail("unknown tool"),
        }
    }

    /// swarm_create as `by` (a thread, "" for the person): the room, then each member launched with the brief.
    pub async fn swarm_create(self: &Arc<Self>, by: &str, a: &Value) -> Res {
        if crate::copy::on() { return fail("a copy run starts no swarm") }
        let topic: String = gs(a, "topic").trim().chars().take(60).collect(); if topic.is_empty() { return fail("a swarm needs a topic") }
        let ms: Vec<Value> = a.get("members").and_then(Value::as_array).cloned().unwrap_or_default();
        if ms.len() < 2 || ms.len() > MAX_MEMBERS { return fail(&format!("a swarm has 2 to {MAX_MEMBERS} members (each {{provider, model?, role?, account?}}, or {{thread, role?}} for an existing thread)")) }
        let caller = if by.is_empty() { None } else { self.inbox.info(by).await };
        let now = now_s(); let goal = gs(a, "goal").trim().to_string(); let seed = gs(a, "seed").trim().to_string();
        // a member with `machine` runs on that linked machine (bots/xswarm.rs): named before anything is made, so a wrong name starts nothing
        let mut links: Vec<Option<String>> = vec![];
        // an existing thread (`thread`) joins as it is (bots/adopt.rs): each is looked at first too, so one that cannot join starts nothing
        let mut adopts: Vec<Option<adopt::Adopted>> = vec![];
        for (m, x) in ms.iter().zip(futures_util::future::join_all(ms.iter().map(|m| self.adopt_spec(by, m, ""))).await) {
            let x = match x { Ok(x) => x, Err(e) => return fail(&e) };
            if let Some(a) = &x { if adopts.iter().flatten().any(|o| o.thread == a.thread) { return fail(&format!("{} is listed twice", a.say())) } }
            links.push(match &x { Some(a) => a.link(), None => match self.member_machine(m) { Ok(l) => l, Err(e) => return fail(&e) } });
            adopts.push(x);
        }
        let mut joining: Vec<Option<adopt::Joining>> = vec![];
        let (rid, plan, project, budget, prompts, briefs) = {
            let _tx = self.tx_lock().await;
            let (rid, plan, project, commit_evs, budget, prompts, briefs) = {
                let w = self.world_read().await;
                let asked = gs(a, "project");
                let project = if !asked.is_empty() { w.projects.iter().find(|(id, p)| !p.2 && (id.as_str() == asked || p.0.eq_ignore_ascii_case(asked))).map(|(id, _)| id.clone()) } else {
                    // the existing threads' own project, else the caller's
                    adopts.iter().flatten().find(|a| a.link().is_none()).map(|a| a.info.project.clone()).or_else(|| caller.as_ref().map(|c| c.project.clone())).filter(|p| !p.is_empty()) };
                let Some(project) = project else { return fail("name the swarm's project (project_list)") };
                for a in adopts.iter().flatten() { if let Err(e) = adopt::may_join(&w, a, "").and_then(|_| if a.link().is_none() { adopt::same_project(&w, a, &project) } else { Ok(()) }) { return fail(&e) } }
                let rid = self.id("r", now); let mut taken: Vec<String> = vec![]; let mut plan = vec![]; let mut evs = vec![];
                for (i, (m, a)) in ms.iter().zip(&adopts).enumerate() {
                    let (prov, model, role) = match a { Some(a) => (a.info.provider.as_str(), a.model(), gs(m, "role")), None => (gs(m, "provider"), crate::settings::models::sanitize_model_now(gs(m, "provider"), gs(m, "model")), gs(m, "role")) };
                    let nm = gate::short_name(role, prov, &model, &taken); taken.push(nm.clone());
                    let meta = match a { Some(a) => a.meta(&nm, gate::color(i), role, now), None => json!({"name":nm,"color":gate::color(i),"role":role,"provider":prov,"model":model}) };
                    // a member elsewhere gets its thread id from its own machine: it joins the room once it has started there
                    let tid = match a { _ if links[i].is_some() => String::new(), Some(a) => a.thread.clone(), None => self.id("t", now) };
                    joining.push(a.as_ref().filter(|_| links[i].is_none()).map(|a| { evs.extend(a.wake_ev(now)); self.joining(&rid, &a.thread) }));
                    if links[i].is_none() { evs.push(json!({"$":"SettingSet","key":format!("room.member.{rid}.{THREAD}{tid}"),"value":meta.to_string(),"at":now})); }
                    plan.push((tid, nm, m.clone(), links[i].clone(), meta));
                }
                // what each is told, and for those here the start itself, are owed from this commit on (`launch_owed`, agents/first.rs)
                let (tier_ov, tier_extra) = (w.setting(crate::agents::tier::SETTING_TIER, ""), w.setting(crate::agents::tier::SETTING_FRONTIER_MODELS, ""));
                // what a member of a swarm that spans machines is told besides: who runs where, and that a claim reaches every machine while files do not
                let spans: Vec<String> = plan.iter().filter_map(|p: &(String, String, Value, Option<String>, Value)| p.3.as_deref().map(|l| format!("{} on {}", p.1, self.x_machine(l)))).collect();
                let spans_note = if spans.is_empty() { String::new() } else { format!("\n\nThis swarm spans machines: {}; the others run on the machine it was started on. Each machine works in its own checkout of the project: a claim locks its paths for every machine, but files travel only through git, so say on the board what you pushed.", spans.join(", ")) };
                let (mut prompts, mut briefs) = (vec![], vec![]);
                for ((tid, nm, m, link, meta), adopted) in plan.iter().zip(&adopts) {
                    let peers: Vec<String> = plan.iter().filter(|x| x.1 != *nm).map(|x| x.1.clone()).collect();
                    let tier = crate::agents::tier::ModelTier::classify(gs(meta, "provider"), gs(meta, "model"), &tier_ov, &tier_extra);
                    let mut prompt = brief_for_tier(&topic, &rid, &goal, nm, gs(m, "role"), &peers, false, tier); if adopted.is_some() { prompt.push_str(adopt::standing(false)) } prompt.push_str(&spans_note); if !seed.is_empty() { prompt.push_str(&format!("\n\nTo start with:\n{seed}")) }
                    briefs.push(match (link, adopted) { (Some(_), _) => String::new(), (None, Some(_)) => { let (id, ev) = self.brief_owed(&rid, tid, &prompt, now); evs.push(ev); id }
                        (None, None) => { evs.push(owe_launch(&rid, tid, by, &launch_args(&project, &prompt, meta, &member_title(nm, &topic), tid, m), now)); String::new() } });
                    prompts.push(prompt);
                }
                let budget = if budgets_on(&w) { gate::swarm_budget(ms.len()).apply_patch(a.get("budget")) } else { Budget::default() };
                let members: Vec<String> = plan.iter().filter(|p| p.3.is_none()).map(|p| format!("{THREAD}{}", p.0)).collect();
                let set = json!({"$":"RoomSet","id":rid,"name":topic,"members":members.join("\n"),"ephemeral":false,"closed":false,"kind":"swarm","project":project,"goal":goal,"by":by,"state":"","reason":"","budget":budget,"at":now});
                let mut all = vec![set]; all.extend(evs);
                let byname = if by.is_empty() { "you".to_string() } else { w.run_bot(by).map(|b| b.name.clone()).or_else(|| caller.as_ref().map(|c| c.title.clone())).unwrap_or_else(|| "the starter".into()) };
                let mut seedp = self.guard_post(&rid, &format!("Swarm started by {byname} with {}.{}{}", plan.iter().map(|p| xswarm::label(&p.1, &p.3.as_deref().map(|l| self.x_machine(l)).unwrap_or_default())).collect::<Vec<_>>().join(", "), if goal.is_empty() { String::new() } else { format!(" Goal: {goal}.") }, if seed.is_empty() { String::new() } else { format!("\n\n{seed}") }), &[], true, now);
                seedp["from"] = json!("hub");
                all.push(seedp);
                (rid, plan, project, w.also(now, all), budget, prompts, briefs)
            };
            if let Err(e) = self.hub.commit_many(&commit_evs).await { return fail(&format!("{e:#}")) }
            (rid, plan, project, budget, prompts, briefs)
        };
        { let _w = self.world_read().await; } // the member cache sees the room before any member's agent lists its tools
        let mut started = vec![]; let mut failed = vec![]; let mut failures = vec![];
        // All local ids are already on the board. Poll every launch concurrently, including
        // linked machines, and report outcomes in the requested order even if they finish out of order.
        let mut launches = Vec::with_capacity(plan.len());
        for (((tid, nm, m, link, meta), (adopted, joining)), (prompt, brief)) in plan.iter().zip(adopts.iter().zip(joining)).zip(prompts.iter().zip(&briefs)) {
            let (rid, topic, goal, project, budget) = (&rid, &topic, &goal, &project, &budget);
            launches.push(async move {
                if let Some(link) = link {
                    let mach = self.x_machine(link);
                    let m = &match adopted { Some(a) => { let mut m = m.clone(); m["thread"] = json!(a.thread); m } None => m.clone() };
                    let there = self.x_join(link, rid, topic, goal, budget, project, meta, m, prompt, &member_title(nm, topic), "", &self.id("j", now)).await
                        .map_err(|e| (format!("{}: {e}", xswarm::label(nm, &mach)), Some(json!({"member":nm,"machine":mach,"error":e}))))?;
                    let th = farid::id(link, &there);
                    self.member_joined(rid, &th, link, meta, None).await
                        .map_err(|e| (format!("{}: {e}", xswarm::label(nm, &mach)), None))?;
                    return Ok(with_adopted(json!({"thread":th,"name":nm,"machine":mach}), adopted.as_ref()))
                }
                if let Some(j) = joining {
                    return match self.onboard(j, brief, prompt).await { Ok(()) => Ok(with_adopted(json!({"thread":tid,"name":nm}), adopted.as_ref())),
                        Err(e) => Err((format!("{nm}: {e}"), Some(json!({"member":nm,"thread":tid,"error":e})))) }
                }
                let r = self.inbox.launch(by, launch_args(project, prompt, meta, &member_title(nm, topic), tid, m)).await; self.launch_told(tid).await;
                match r {
                    Ok(t) if &t == tid => Ok(json!({"thread":t,"name":nm})),
                    Ok(t) => Err((format!("{nm}: started as {t}, not the id the room lists"), None)),
                    Err(mut e) => {
                        e["member"] = json!(nm);
                        Err((format!("{nm}: {}", gs(&e, "error")), Some(e)))
                    }
                }
            });
        }
        let mut gone: Vec<String> = vec![];
        for (result, p) in futures_util::future::join_all(launches).await.into_iter().zip(&plan) {
            match result {
                Ok(row) => started.push(row),
                // (one that did not start on another machine was never in the room)
                Err((why, detail)) => { failed.push(why); failures.extend(detail); if p.3.is_none() { gone.push(format!("{THREAD}{}", p.0)) } }
            }
        }
        if !failed.is_empty() { // a member that did not start is no member; one that joined meanwhile stays
            let _tx = self.tx_lock().await;
            let evs = {
                let w = self.world_read().await;
                w.room(&rid).cloned().map(|r| {
                    w.also(now_s(), vec![r.set_ev(now_s(), |x| {
                        x.members.retain(|m| !gone.contains(m));
                        if x.members.is_empty() { x.state = "stopped".into() }
                    }), self.guard_post(&rid, &format!("Not started: {}", failed.join("; ")), &[], true, now_s())])
                })
            };
            if let Some(evs) = evs { let _ = self.hub.commit_many(&evs).await; }
        }
        if started.is_empty() {
            return (false, json!({"room":rid,"error":failed.join("; "),"members":[],"failed":failed,"failures":failures}))
        }
        (true, json!({"room":rid,"members":started,"failed":failed,"failures":failures,"note":"The swarm runs on its own: its members post on the board (room_read it), and you hear when it pauses or ends with a synthesis. swarm_control pauses, resumes, stops, adds or removes members."}))
    }

    /// A member's start has been asked for and answered: owed no longer (one that started says so in its own first commit, agents/launch.rs).
    async fn launch_told(&self, tid: &str) { let k = first::key(first::LAUNCH, tid); let open = { let w = self.world_read().await; !w.setting(&k, "").is_empty() }; if open { let _ = self.hub.commit(&first::done(first::LAUNCH, tid, now_s())).await; } }
    /// The members the last run of this hub listed in a swarm's room and did not start: started now, unless the swarm is over, the member was taken out, or its thread is there.
    pub(super) async fn launch_owed(self: &Arc<Self>) {
        if crate::copy::on() || crate::guard::safe() { return }
        let prefix = first::key(first::LAUNCH, "");
        let owed: Vec<(String, Value)> = { let w = self.world_read().await; w.settings.entries_with_prefix(&prefix) }.into_iter().filter(|(_, v)| !v.is_empty()).filter_map(|(k, v)| Some((k.strip_prefix(&prefix)?.to_string(), serde_json::from_str(&v).unwrap_or(Value::Null)))).collect();
        if owed.is_empty() { return }
        let b = self.clone(); let hold = crate::guard::carry_wait();
        tokio::spawn(async move { tokio::time::sleep(std::time::Duration::from_secs(hold)).await;
            for (tid, v) in owed {
                let (rid, key) = (gs(&v, "room").to_string(), format!("{THREAD}{tid}"));
                let listed = { let w = b.world_read().await; w.room(&rid).is_some_and(|r| !r.deleted && r.state != "stopped" && r.state != "done" && r.members.contains(&key)) };
                if !listed || b.inbox.info(&tid).await.is_some() { b.launch_told(&tid).await; continue }
                let r = b.inbox.launch(gs(&v, "by"), v["args"].clone()).await; b.launch_told(&tid).await;
                if let Err(e) = r {
                    let _tx = b.tx_lock().await; let now = now_s();
                    let evs = { let w = b.world_read().await; let nm = member_name(&w, &rid, &key); w.room(&rid).cloned().map(|r| w.also(now, vec![r.set_ev(now, |x| x.members.retain(|m| m != &key)), b.guard_post(&rid, &format!("Not started: {nm}: {}", gs(&e, "error")), &[], true, now)])) };
                    if let Some(evs) = evs { let _ = b.hub.commit_many(&evs).await; }
                }
            } });
    }
    /// The linked machine a member spec names with `machine` (a machine's name or link id): None for this machine (no `machine`, or a word that means it).
    pub(super) fn member_machine(&self, m: &Value) -> Result<Option<String>, String> {
        let word = gs(m, "machine").trim().trim_start_matches('~');
        if word.is_empty() || super::mesh::RESERVED.iter().any(|r| super::mesh::word(r) == super::mesh::word(word)) { return Ok(None) }
        match self.machine_link(word).or_else(|| self.x_link_away(word)) { Some(l) => Ok(Some(l)),
            None => { let have: Vec<String> = self.machines().into_iter().map(|x| if x.1.is_empty() { x.0 } else { x.1 }).collect();
                Err(if have.is_empty() { format!("no machine is linked to this one, so no member can run on \"{word}\": link it under Settings, Machines") } else { format!("no linked machine is called \"{word}\" (linked: {})", have.join(", ")) }) } }
    }
    /// A member that started on another machine joins the room here, its home: the member, its name and colour, the machine remembered as told, and (a
    /// later join) the announcement.
    async fn member_joined(&self, rid: &str, th: &str, link: &str, meta: &Value, announce: Option<&str>) -> Result<(), String> {
        let now = now_s(); let key = format!("{THREAD}{th}"); let _tx = self.tx_lock().await;
        let evs = { let w = self.world_read().await; let Some(r) = w.room(rid).cloned() else { return Err("the swarm is gone".into()) };
            let mut evs = vec![r.set_ev(now, |x| if !x.members.contains(&key) { x.members.push(key.clone()) }), json!({"$":"SettingSet","key":format!("room.member.{rid}.{key}"),"value":meta.to_string(),"at":now})];
            if let Some(e) = Bots::x_link_ev(&w, rid, link, now) { evs.push(e) }
            if let Some(text) = announce { evs.push(self.guard_post(rid, text, &[], true, now)) }
            w.also(now, evs) };
        self.hub.commit_many(&evs).await.map(|_| ()).map_err(|e| format!("{e:#}"))
    }

    /// swarm_control: the person ("") or the swarm's starter (the uberbot for the person) pauses, resumes, stops, adds or removes a member, or sets the budget.
    pub async fn swarm_control(self: &Arc<Self>, by: &str, a: &Value) -> Res {
        let now = now_s();
        // add with an existing thread (`thread`, or `member.thread`): bots/adopt.rs. `adopt` is the same act as a machine with a copy of the swarm asks it.
        let act = match gs(a, "action") { "adopt" => "add", x => x };
        let spec = if act == "add" { adopt_member(a) } else { None };
        if spec.is_none() && gs(a, "action") == "adopt" { return fail("adopt: the thread that joins (thread)") }
        // what the thread is, asked before the lock (its own machine may have to say); said after what the caller may do is checked
        let mut found = None;
        if let Some(m) = &spec { let here = { let w = self.world_read().await; w.rooms.values().find(|r| !r.deleted && r.swarm() && (r.id == room_word(&w, gs(a, "room")) || r.name.eq_ignore_ascii_case(gs(a, "room"))) && xswarm::home_of(&w, &r.id).is_none()).map(|r| r.id.clone()) };
            if let Some(room) = here { found = Some(self.adopt_spec(by, m, &room).await) } }
        let _tx = self.tx_lock().await;
        let w = self.world_read().await;
        let room = gs(a, "room"); let room = room_word(&w, room);
        let Some(r) = w.rooms.values().find(|r| !r.deleted && r.swarm() && (r.id == room || r.name.eq_ignore_ascii_case(room))).cloned() else { return fail("no such swarm") };
        // a copy of another machine's swarm: the person's control is done on its home (bots/xswarm.rs)
        if let Some(link) = xswarm::home_of(&w, &r.id) {
            if !by.is_empty() && w.triage_thread() != by { return fail(&format!("this swarm runs on {}: its starter controls it there; members are equals and post on the board instead", self.x_machine(&link))) }
            // a member added from here runs here unless a machine is named; the home knows this machine by the link, and no third machine by our name for it
            let mut a = a.clone();
            if let Some(m) = &spec {
                // an existing thread here, or one of its home's: the home adds it, by the name it knows it by (`<link>~<id>` is one of its own)
                let id = match self.adopt_id(by, m) { Ok(Some(id)) => id, Ok(None) => String::new(), Err(e) => return fail(&e) };
                if farid::is(&id) && farid::link(&id) != link { return fail(&format!("this swarm runs on {}: from here a thread of this machine or of {} can join it; add this one from {}", self.x_machine(&link), self.x_machine(&link), self.x_machine(&link))) }
                a = json!({"action":"adopt","thread":id,"role":gs(m, "role"),"provider":gs(m, "provider"),"project":gs(m, "project")});
            } else if act == "add" {
                let m = a.get("member").cloned().unwrap_or_else(|| json!({"machine":gs(&a, "machine")}));
                let word = match self.member_machine(&m) { Err(e) => return fail(&e), Ok(None) => xswarm::CALLER.to_string(), Ok(Some(l)) if l == link => String::new(),
                    Ok(Some(l)) => return fail(&format!("this swarm runs on {}: from here a member can be added on this machine or on {}; add one on {} from {}", self.x_machine(&link), self.x_machine(&link), self.x_machine(&l), self.x_machine(&link))) };
                if a.get("member").is_some() { a["member"]["machine"] = json!(word) } else { a["machine"] = json!(word) }
            }
            let rid = r.id.clone(); drop(w); drop(_tx); return self.x_act_send(&rid, &link, &a).await
        }
        if !by.is_empty() && by != r.by && w.triage_thread() != by { return fail("only the person or the swarm's starter controls it; members are equals and post on the board instead") }
        if r.ended() && act != "budget" { return fail(&format!("the swarm is over ({})", r.state)) }
        let who = if by.is_empty() { "the person".to_string() } else { w.run_bot(by).map(|b| b.name.clone()).unwrap_or_else(|| "its starter".into()) };
        match act {
            "pause" => { let ev = w.also(now, vec![r.set_ev(now, |x| { x.state = "paused".into(); x.reason = "person".into() }), self.guard_post(&r.id, &format!("Paused by {who}."), &["pause"], true, now)]);
                drop(w);
                self.hub.commit_many(&ev).await.map_or_else(|e| fail(&format!("{e:#}")), |_| (true, json!({"room":r.id,"state":"paused"}))) }
            // resume: the pause's facts go, the posts held while it was paused are delivered, and a budget that is still used up gets a little more
            // (resuming into a spent budget would pause again at the next post); raise: the part that ran out half again (the person's own word has no cap)
            "resume" | "raise" => {
                let used = xswarm::used_all(&w, &r.id);
                let hit = if budgets_on(&w) {
                    r.budget.hit(&used).or_else(|| need_rec(&w, &r.id)["part"].as_str().filter(|_| act == "raise").and_then(|p| ["posts", "turns", "tokens"].into_iter().find(|x| *x == p)))
                } else { None };
                let mut budget = r.budget; let mut said = String::new();
                if let Some(part) = hit { let (cur, dflt) = (part_of(&r.budget, part).max(part_of(&used, part)), part_of(&gate::SWARM_BUDGET, part));
                    let to = if act == "raise" { cur + (cur / 2).max(dflt / 2).max(1) } else { cur + (dflt / 4).max(1) }; set_part(&mut budget, part, to); said = format!(" Budget {part}: {to}.") }
                let mut ev = vec![r.set_ev(now, |x| { x.state = String::new(); x.reason = String::new(); x.budget = budget }), self.guard_post(&r.id, &format!("Resumed by {who}.{said} Carry on from the board."), &["resume"], false, now)];
                ev.extend(self.resume_facts(&w, &r, by.is_empty(), now));
                let ev = w.also(now, ev);
                drop(w);
                if let Err(e) = self.hub.commit_many(&ev).await { return fail(&format!("{e:#}")) }
                let ths = r.threads(); drop(_tx); self.give_later(&r.id, &ths, &ths, now).await; (true, json!({"room":r.id,"state":"active","budget":budget})) }
            // a member that failed: its sign-in (a Claude or Codex account opens its own sign-in; another CLI's sign-in runs in a terminal on the member's thread),
            // its turn again, or its work moved to a new Claude member (the failed one leaves)
            "signin" | "retry" | "move" => {
                let th = gs(a, "thread").rsplit('|').next().unwrap_or("").to_string(); let key = format!("{THREAD}{th}");
                if th.is_empty() || !r.members.contains(&key) { return fail("no such member (its thread)") }
                let meta = member_meta(&w, &r.id, &key); let nm = meta["name"].as_str().unwrap_or("peer").to_string();
                drop(w); drop(_tx);
                // a member on another machine: its turn is asked again there; its sign-in is that machine's
                if farid::is(&th) && act != "move" { let mach = self.x_machine(&farid::link(&th));
                    if act == "signin" { return fail(&format!("{nm} runs on {mach}: sign in to its agent there (Settings, Agents on {mach}), or move its part to Claude here")) }
                    return match self.x_tell(&th, &format!("room:{}:retry:{now}", r.id), &format!("[#{}] {who} asks you to carry on: your last turn failed. Read the board (room_read {{room: \"{}\"}}) and go on with your part.", r.name, r.id), true).await {
                        Ok(()) => (true, json!({"room":r.id,"thread":th})), Err(e) => fail(&format!("{nm} on {mach} was not asked again: {e}")) } }
                let info = self.x_info(&th).await.unwrap_or_default();
                let prov = if info.provider.is_empty() { meta["provider"].as_str().unwrap_or("").to_string() } else { info.provider.clone() };
                match act {
                    "signin" => {
                        if matches!(prov.as_str(), "claude" | "codex") {
                            let raw = self.hub.setting(&crate::settings::accounts::binding_key(&th, &prov)).await.unwrap_or_default();
                            let id = serde_json::from_str::<Value>(&raw).ok().and_then(|b| b["id"].as_str().map(str::to_string)).unwrap_or_default();
                            if !id.is_empty() { return (true, json!({"room":r.id,"thread":th,"open":format!("account:{id}")})) }
                        }
                        let Some(cmd) = signin_cmd(&prov) else { return fail(&format!("{} signs in under Settings › Agents", need::provider_say(&prov))) };
                        let (ok, o) = crate::term::tools::call(&self.hub, &th, "terminal_open", &json!({"command":cmd,"title":format!("Sign in to {}", need::provider_say(&prov))})).await.unwrap_or((false, json!({"error":"terminals are not available"})));
                        if !ok { return fail(o["error"].as_str().unwrap_or("could not open a terminal")) }
                        (true, json!({"room":r.id,"thread":th,"open":format!("thread:{th}"),"terminal":o["id"]}))
                    }
                    "retry" => { let _ = self.inbox_ride(&th, &format!("room:{}:retry:{now}", r.id), &format!("[#{}] {who} asks you to carry on: your last turn failed. Read the board (room_read {{room: \"{}\"}}) and go on with your part.", r.name, r.id)).await;
                        (true, json!({"room":r.id,"thread":th})) }
                    _ => { // move: a Claude member with the same role joins, then the failed one leaves (its claims go)
                        let role = meta["role"].as_str().unwrap_or("").to_string();
                        let full = r.members.len() >= MAX_MEMBERS; // a full swarm frees the failed member's place first
                        if full { let (ok, x) = Box::pin(self.swarm_control(by, &json!({"room":r.id,"action":"remove","thread":th}))).await; if !ok { return (false, x) } }
                        let (ok, added) = Box::pin(self.swarm_control(by, &json!({"room":r.id,"action":"add","member":{"provider":"claude","role":role}}))).await;
                        if !ok { return (false, added) }
                        if !full { let (ok, x) = Box::pin(self.swarm_control(by, &json!({"room":r.id,"action":"remove","thread":th}))).await; if !ok { return (false, x) } }
                        let _tx2 = self.tx_lock().await;
                        let evs = {
                            let w = self.world_read().await; let mut rec = need_rec(&w, &r.id); if let Some(f) = rec["failed"].as_array_mut() { f.retain(|x| x["thread"] != th.as_str()) }
                            w.also(now, vec![need_ev(&r.id, &rec, now), self.guard_post(&r.id, &format!("{nm}'s part moved to {} (Claude).", added["name"].as_str().unwrap_or("a new member")), &[], false, now)])
                        };
                        let _ = self.hub.commit_many(&evs).await;
                        (true, json!({"room":r.id,"removed":th,"thread":added["thread"],"name":added["name"]}))
                    }
                }
            }
            "stop" => { drop(w); self.end_unlocked(&r, "stopped", "", &who, now).await; (true, json!({"room":r.id,"state":"stopped"})) }
            "budget" => {
                let ev = w.also(now, vec![r.set_ev(now, |y| { y.budget = y.budget.apply_patch(a.get("budget")); })]);
                drop(w);
                self.hub.commit_many(&ev).await.map_or_else(|e| fail(&format!("{e:#}")), |_| (true, json!({"room":r.id}))) }
            "remove" => { let th = gs(a, "thread"); let key = format!("{THREAD}{th}");
                let th = if r.members.contains(&key) { th.to_string() } else { names(&w, &r).into_iter().find(|(_, n)| n.eq_ignore_ascii_case(gs(a, "member")) || n.eq_ignore_ascii_case(th)).and_then(|(m, _)| m.strip_prefix(THREAD).map(str::to_string)).unwrap_or_default() };
                if th.is_empty() { return fail("no such member (its thread or name)") }
                let key = format!("{THREAD}{th}"); let meta = member_meta(&w, &r.id, &key); let (nm, own) = (meta["name"].as_str().unwrap_or("peer").to_string(), meta["adopted"].as_u64().unwrap_or(0) > 0);
                let mine: Vec<(String, Value)> = claims(&w, &r.id).into_iter().filter(|(_, c)| c["thread"] == th.as_str()).collect();
                let ev = w.also(now, vec![r.set_ev(now, |x| x.members.retain(|m| m != &key)), self.guard_post(&r.id, &format!("{nm} left the swarm ({who} removed it)."), &[], true, now)]);
                drop(w);
                if let Err(e) = self.hub.commit_many(&ev).await { return fail(&format!("{e:#}")) }
                self.swarm.released.lock().unwrap().remove(&(r.id.clone(), th.clone())); // (one that joins again hears only what is new then)
                drop(_tx); self.release(&mine, now).await;
                if farid::is(&th) { return (true, json!({"room":r.id,"removed":th})) } // (its own machine tells it, from the sync)
                let _ = self.inbox_note(&th, &format!("room:{}:removed", r.id), &format!("[#{}] You were removed from the swarm: nothing more is needed from you there.{}", r.name, if own { " This thread is yours as before: carry on with your own work." } else { "" })).await;
                (true, json!({"room":r.id,"removed":th})) }
            "add" if spec.is_some() => {
                let ad = match found { Some(Ok(Some(x))) => x, Some(Err(e)) => return fail(&e), _ => return fail("no such swarm") };
                let key = format!("{THREAD}{}", ad.thread); let role = spec.as_ref().map(|m| gs(m, "role").to_string()).unwrap_or_default();
                // (asked twice: it is a member, as it was)
                if r.members.contains(&key) { return (true, with_adopted(json!({"room":r.id,"thread":ad.thread,"name":member_name(&w, &r.id, &key),"already":true}), Some(&ad))) }
                if r.members.len() >= MAX_MEMBERS { return fail(&format!("a swarm has at most {MAX_MEMBERS} members")) }
                let link = ad.link();
                if let Err(e) = adopt::may_join(&w, &ad, &r.id).and_then(|_| if link.is_none() { adopt::same_project(&w, &ad, &r.project) } else { Ok(()) }) { return fail(&e) }
                let taken: Vec<String> = names(&w, &r).into_iter().map(|x| x.1).collect();
                let model = ad.model(); let nm = gate::short_name(&role, &ad.info.provider, &model, &taken);
                let meta = ad.meta(&nm, gate::color(r.members.len()), &role, now);
                let tier = crate::agents::tier::ModelTier::classify(&ad.info.provider, &model, &w.setting(crate::agents::tier::SETTING_TIER, ""), &w.setting(crate::agents::tier::SETTING_FRONTIER_MODELS, ""));
                let mut prompt = brief_for_tier(&r.name, &r.id, &r.goal, &nm, &role, &taken, true, tier); prompt.push_str(adopt::standing(true));
                let title = if ad.info.title.trim().is_empty() { String::new() } else { format!(" with its thread \"{}\"", ad.info.title.trim()) };
                if let Some(link) = link {
                    let mach = self.x_machine(&link); let after = w.room_meta.get(&r.id).and_then(|q| q.back()).map(|p| p.id.clone()).unwrap_or_default();
                    drop(w); drop(_tx);
                    prompt.push_str(&format!("\n\nThis swarm spans machines: you run on {mach}, the swarm was started on another. Each machine works in its own checkout of the project: a claim locks its paths for every machine, but files travel only through git, so say on the board what you pushed."));
                    prompt.push_str(&self.board_so_far(&r).await);
                    let mut m = spec.clone().unwrap_or_default(); m["thread"] = json!(ad.thread);
                    return match self.x_join(&link, &r.id, &r.name, &r.goal, &r.budget, &r.project, &meta, &m, &prompt, "", &after, &self.id("j", now)).await {
                        Ok(_) => match self.member_joined(&r.id, &ad.thread, &link, &meta, Some(&format!("{} joined the swarm{title} (added by {who}).", xswarm::label(&nm, &mach)))).await { Ok(()) => (true, with_adopted(json!({"room":r.id,"thread":ad.thread,"name":nm,"machine":mach}), Some(&ad))), Err(e) => fail(&e) },
                        Err(e) => fail(&format!("{} did not join: {e}", ad.say())),
                    }
                }
                let ann = self.guard_post(&r.id, &format!("{nm} joined the swarm{title} (added by {who})."), &[], true, now); let ann_id = gs(&ann, "id").to_string();
                let mut evs = vec![r.set_ev(now, |x| x.members.push(key.clone())), json!({"$":"SettingSet","key":format!("room.member.{}.{key}", r.id),"value":meta.to_string(),"at":now}),
                    // it hears the board from here (its brief has what came before), also when it was a member once before
                    json!({"$":"SettingSet","key":format!("room.joined.{}.{key}", r.id),"value":ann_id,"at":now}), json!({"$":"SettingSet","key":format!("room.heard.{}.{key}", r.id),"value":"","at":now}), ann];
                evs.extend(ad.wake_ev(now)); let evs = w.also(now, evs); drop(w);
                prompt.push_str(&self.board_so_far(&r).await);
                let (brief, owed) = self.brief_owed(&r.id, &ad.thread, &prompt, now); let mut evs = evs; evs.push(owed);
                let joining = self.joining(&r.id, &ad.thread);
                if let Err(e) = self.hub.commit_many(&evs).await { return fail(&format!("{e:#}")) }
                drop(_tx); { let _w = self.world_read().await; }
                match self.onboard(joining, &brief, &prompt).await {
                    Ok(()) => (true, with_adopted(json!({"room":r.id,"thread":ad.thread,"name":nm}), Some(&ad))),
                    Err(e) => { let _tx2 = self.tx_lock().await;
                        let evs = { let w = self.world_read().await; w.room(&r.id).cloned().map(|r2| w.also(now_s(), vec![r2.set_ev(now_s(), |x| x.members.retain(|m| m != &key)), self.guard_post(&r.id, &format!("{nm} did not join: {e}"), &[], true, now_s())])) };
                        if let Some(evs) = evs { let _ = self.hub.commit_many(&evs).await; }
                        fail(&format!("{} did not join: {e}", ad.say())) }
                } }
            "add" => { if r.members.len() >= MAX_MEMBERS { return fail(&format!("a swarm has at most {MAX_MEMBERS} members")) }
                let m = a.get("member").cloned().unwrap_or_else(|| json!({"provider":gs(a, "provider"),"model":gs(a, "model"),"role":gs(a, "role"),"account":gs(a, "account"),"machine":gs(a, "machine"),"project":gs(a, "project")}));
                let (prov, model) = (gs(&m, "provider"), crate::settings::models::sanitize_model_now(gs(&m, "provider"), gs(&m, "model")));
                let taken: Vec<String> = names(&w, &r).into_iter().map(|x| x.1).collect();
                let nm = gate::short_name(gs(&m, "role"), prov, &model, &taken);
                // a member on a linked machine (`machine`): started there first, then listed here
                match self.member_machine(&m) { Err(e) => return fail(&e), Ok(None) => {}, Ok(Some(link)) => {
                    let mach = self.x_machine(&link);
                    let meta = json!({"name":nm,"color":gate::color(r.members.len()),"role":gs(&m, "role"),"provider":prov,"model":model});
                    let (tier_ov, tier_extra) = (w.setting(crate::agents::tier::SETTING_TIER, ""), w.setting(crate::agents::tier::SETTING_FRONTIER_MODELS, ""));
                    let tier = crate::agents::tier::ModelTier::classify(prov, &model, &tier_ov, &tier_extra);
                    let after = w.room_meta.get(&r.id).and_then(|q| q.back()).map(|p| p.id.clone()).unwrap_or_default();
                    drop(w); drop(_tx);
                    let mut prompt = brief_for_tier(&r.name, &r.id, &r.goal, &nm, gs(&m, "role"), &taken, true, tier);
                    prompt.push_str(&format!("\n\nThis swarm spans machines: you run on {mach}, the swarm was started on another. Each machine works in its own checkout of the project: a claim locks its paths for every machine, but files travel only through git, so say on the board what you pushed."));
                    return match self.x_join(&link, &r.id, &r.name, &r.goal, &r.budget, &r.project, &meta, &m, &prompt, &member_title(&nm, &r.name), &after, &self.id("j", now)).await {
                        Ok(there) => { let th = farid::id(&link, &there);
                            match self.member_joined(&r.id, &th, &link, &meta, Some(&format!("{} joined the swarm (added by {who}).", xswarm::label(&nm, &mach)))).await { Ok(()) => (true, json!({"room":r.id,"thread":th,"name":nm,"machine":mach})), Err(e) => fail(&e) } }
                        Err(e) => fail(&format!("{} did not start: {e}", xswarm::label(&nm, &mach))),
                    } } }
                let tid = self.id("t", now); let key = format!("{THREAD}{tid}");
                let ann = self.guard_post(&r.id, &format!("{nm} joined the swarm (added by {who})."), &[], true, now); let ann_id = gs(&ann, "id").to_string();
                let (tier_ov, tier_extra) = (w.setting(crate::agents::tier::SETTING_TIER, ""), w.setting(crate::agents::tier::SETTING_FRONTIER_MODELS, ""));
                let tier = crate::agents::tier::ModelTier::classify(prov, &model, &tier_ov, &tier_extra);
                let args = launch_args(&r.project, &brief_for_tier(&r.name, &r.id, &r.goal, &nm, gs(&m, "role"), &taken, true, tier), &json!({"provider":prov,"model":model}), &member_title(&nm, &r.name), &tid, &m);
                let starter = if by.is_empty() { r.by.clone() } else { by.to_string() };
                let ev = w.also(now, vec![r.set_ev(now, |x| x.members.push(key.clone())), owe_launch(&r.id, &tid, &starter, &args, now),
                    json!({"$":"SettingSet","key":format!("room.member.{}.{key}", r.id),"value":json!({"name":nm,"color":gate::color(r.members.len()),"role":gs(&m, "role"),"provider":prov,"model":model}).to_string(),"at":now}),
                    json!({"$":"SettingSet","key":format!("room.joined.{}.{key}", r.id),"value":ann_id,"at":now}), ann]);
                drop(w);
                if let Err(e) = self.hub.commit_many(&ev).await { return fail(&format!("{e:#}")) }
                drop(_tx); { let _w = self.world_read().await; }
                let started = self.inbox.launch(&starter, args).await; self.launch_told(&tid).await;
                match started { Ok(t) => (true, json!({"room":r.id,"thread":t,"name":nm})), Err(mut e) => {
                    let _tx2 = self.tx_lock().await;
                    let evs = { let w = self.world_read().await; w.room(&r.id).cloned().map(|r2| w.also(now_s(), vec![r2.set_ev(now_s(), |x| x.members.retain(|m| m != &key))])) };
                    if let Some(evs) = evs { let _ = self.hub.commit_many(&evs).await; }
                    e["error"] = json!(format!("{nm} did not start: {}", gs(&e, "error"))); (false, e) } } }
            _ => fail("action: pause, resume, raise, stop, add, remove, budget, signin, retry or move"),
        }
    }

    /// Batch-read up to `limit` newest `RoomPosted` events from `lines` (1-based store line numbers),
    /// stopping before `stop_id` if non-empty, returned oldest-first as `(0-based line, Arc<Value>)`.
    pub(super) fn read_room_events(&self, lines: &[usize], limit: usize, stop_id: &str) -> Vec<(usize, Arc<Value>)> {
        read_room_events_from_store(&self.hub.store, lines, limit, stop_id)
    }

    /// Async version of `read_room_events`: checks `SWARM_EVENT_CACHE` first and offloads any
    /// `store.get_many` misses + JSON parsing to `tokio::task::spawn_blocking` so archive reads
    /// never block Tokio async worker threads.
    pub(super) async fn read_room_events_async(&self, lines: &[usize], limit: usize, stop_id: &str) -> Vec<(usize, Arc<Value>)> {
        if lines.is_empty() || limit == 0 { return vec![] }
        let store = self.hub.store.clone();
        let store_id = store.instance_id();
        let cache = SWARM_EVENT_CACHE.get_or_init(Default::default);
        // Fast path: if the newest `limit` lines are all in `SWARM_EVENT_CACHE`, avoid `spawn_blocking`.
        let start = lines.len().saturating_sub(limit);
        let fast_cand: Vec<usize> = lines[start..].iter().rev().filter(|&&l| l > 0).map(|&l| l - 1).collect();
        if !fast_cand.is_empty() {
            let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
            let mut out = Vec::with_capacity(fast_cand.len());
            let mut all_hit = true;
            for &idx in &fast_cand {
                if let Some(e) = g.get((store_id, idx)) {
                    if !stop_id.is_empty() && gs(&e, "id") == stop_id {
                        out.reverse();
                        return out;
                    }
                    out.push((idx, e));
                    if out.len() >= limit { break }
                } else {
                    all_hit = false;
                    break;
                }
            }
            if all_hit && (out.len() >= limit || start == 0) {
                out.reverse();
                return out;
            }
        }
        let lines = lines.to_vec();
        let stop_id = stop_id.to_owned();
        tokio::task::spawn_blocking(move || read_room_events_from_store(&store, &lines, limit, &stop_id))
            .await
            .unwrap_or_default()
    }

    /// Progressive backwards reader (chunks `8 -> 32 -> 200`, capped at `limit`): stops as soon as
    /// every distinct non-empty `since` watermark in `targets` has been seen (including each matched
    /// event so `positions` maps `since -> idx + 1` identically to a full `limit`-event read).
    /// Offloads `store.get_many` misses to `tokio::task::spawn_blocking`.
    pub(super) async fn read_room_events_until_async(&self, lines: &[usize], limit: usize, targets: &HashSet<String>) -> Vec<(usize, Arc<Value>)> {
        if lines.is_empty() || limit == 0 { return vec![] }
        let store = self.hub.store.clone();
        let store_id = store.instance_id();
        let cache = SWARM_EVENT_CACHE.get_or_init(Default::default);
        // Fast path: walk newest-first in `SWARM_EVENT_CACHE`; if cached entries alone satisfy all
        // `targets` (or reach `limit` / start of room), return with zero `store.get_many` calls.
        {
            let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
            let mut rem: HashSet<&str> = targets.iter().map(String::as_str).collect();
            let mut out = Vec::new();
            let mut all_hit = true;
            for &l in lines.iter().rev() {
                if l == 0 { continue }
                let idx = l - 1;
                let Some(e) = g.get((store_id, idx)) else {
                    all_hit = false;
                    break;
                };
                rem.remove(gs(&e, "id"));
                out.push((idx, e));
                if rem.is_empty() || out.len() >= limit {
                    out.reverse();
                    return out;
                }
            }
            if all_hit {
                out.reverse();
                return out;
            }
        }
        let lines = lines.to_vec();
        let targets = targets.clone();
        tokio::task::spawn_blocking(move || read_room_events_until_from_store(&store, &lines, limit, &targets))
            .await
            .unwrap_or_default()
    }

    /// Snapshot extracted from `World` for `board_from` so `room_page` acquires `bots.world` only once.
    pub(super) fn board_snap(w: &World, room: &str) -> Option<BoardSnap> {
        let r = w.room(room)?.clone();
        let need_rec = need_rec(w, room);
        let members: Vec<(String, String, Value)> = names(w, &r).into_iter().map(|(m, n)| { let meta = member_meta(w, &r.id, &m); (m, n, meta) }).collect();
        let proj_root = w.projects.get(&r.project).filter(|(_, root, rem)| !rem && !root.is_empty()).map(|(_, root, _)| root.clone()).unwrap_or_default();
        let lines = w.room_lines.get(room).cloned().unwrap_or_default();
        let cl = claims(w, room);
        let used = xswarm::used_all(w, room);
        let home = xswarm::home_of(w, room);
        let waiting = if home.is_some() { xswarm::outbox(w, room) } else { vec![] };
        let me = if home.is_some() { w.setting(&xswarm::me_key(room), "") } else { String::new() };
        Some(BoardSnap { r, members, lines, cl, need_rec, proj_root, used, home, waiting, me })
    }
    /// The board as the clients and room_read show it: the room, its members with their live state, the posts (after `since`), the open claims.
    pub async fn board(&self, room: &str, since: &str, limit: usize, for_agent: bool) -> Option<Value> {
        let snap = { let w = self.world_read().await; Self::board_snap(&w, room)? };
        Some(self.board_from(room, snap, since, limit, for_agent).await)
    }
    pub(super) async fn board_from(&self, room: &str, snap: BoardSnap, since: &str, limit: usize, for_agent: bool) -> Value {
        let mode = if for_agent { BoardMode::Agent } else { BoardMode::Board };
        self.board_from_mode(room, snap, since, limit, mode).await
    }
    pub(super) async fn board_from_mode(&self, room: &str, snap: BoardSnap, since: &str, limit: usize, mode: BoardMode) -> Value {
        let (mut out, deferred) = self.board_from_mode_deferred(room, snap, since, limit, mode).await;
        if let Some(rp) = deferred {
            if let Some(o) = out.as_object_mut() {
                o.insert("posts".into(), rp.posts.as_ref().clone());
            }
        }
        out
    }

    pub(super) async fn board_from_mode_deferred(&self, room: &str, snap: BoardSnap, since: &str, limit: usize, mode: BoardMode) -> (Value, Option<super::api::DeferredRoomPosts>) {
        let BoardSnap { r, members, lines, cl, need_rec, proj_root, used, home, waiting, me } = snap;
        let now_x = now_s();
        // a copy shows the budget as its home counts it
        let used = if home.is_some() { self.x().used_of(&r.id).unwrap_or(used) } else { used };
        // where each member runs: "" for this machine, else the machine's name as this one calls it
        let mach_of = |th: &str| if farid::is(th) { self.x_machine(&farid::link(th)) } else { String::new() };
        let for_agent = matches!(mode, BoardMode::Agent);
        let color: HashMap<String, String> = members.iter().map(|(m, _, meta)| (m.clone(), meta["color"].as_str().unwrap_or("").to_string())).collect();
        let member_threads: Vec<String> = members.iter().filter_map(|(m, _, _)| m.strip_prefix(THREAD).map(str::to_string)).collect();
        let mut infos = self.x_info_many(&member_threads).await;
        let mut ms = vec![];
        for (i, (m, n, meta)) in members.iter().enumerate() {
            let (thread, info) = match m.strip_prefix(THREAD) { Some(t) => (t.to_string(), infos.remove(t)), None => (String::new(), None) };
            let c = if meta["color"].is_string() { meta["color"].as_str().unwrap().to_string() } else { gate::color(i).to_string() };
            // a member elsewhere: its machine, whether that machine answers, and when it last reported; one out of reach shows that, not a state it may have left
            let far = farid::is(&thread); let machine = mach_of(&thread); let reach = self.x_member_reach(home.as_deref(), &thread, now_x);
            let state = if far && !reach.up() { reach.word() } else if far && info.is_none() { "connecting" } else { info.as_ref().map_or(if thread.is_empty() { "bot" } else { "removed" }, |x| x.word()) };
            let mut row = json!({"member":m,"thread":thread,"name":n,"color":c,"role":meta["role"],"provider":info.as_ref().map(|x| x.provider.clone()).filter(|p| !p.is_empty()).unwrap_or_else(|| meta["provider"].as_str().unwrap_or("").into()),
                "model":info.as_ref().map(|x| x.model.clone()).filter(|p| !p.is_empty()).unwrap_or_else(|| meta["model"].as_str().unwrap_or("").into()),"state":state,"title":info.map(|x| x.title).unwrap_or_default(),
                "machine":machine,"label":xswarm::label(n, &machine)});
            if far { let seen = self.x_seen_at(&thread);
                row["link"] = json!(farid::link(&thread)); row["reach"] = json!(reach.word()); row["reachSay"] = json!(match reach { xswarm::Reach::Live => String::new(), xswarm::Reach::Reconnecting(_) => "reconnecting…".to_string(), xswarm::Reach::Offline(s) => format!("offline since {}", super::api::ago(now_x, s)) }); row["since"] = json!(reach.since()); row["seen"] = json!(seen);
                row["where"] = json!(match reach { xswarm::Reach::Live => format!("on {machine}"), xswarm::Reach::Reconnecting(_) => format!("on {machine} · reconnecting…"), xswarm::Reach::Offline(s) => format!("on {machine} · offline since {}", super::api::ago(now_x, s)) });
                // what inspecting the member says: its machine, whether the link to it answers, when it last reported
                row["about"] = json!(format!("{} runs on {machine}. Link: {}. {}", xswarm::label(n, &machine), match reach { xswarm::Reach::Live => "live".to_string(), xswarm::Reach::Reconnecting(_) => "reconnecting".to_string(), xswarm::Reach::Offline(s) => format!("offline since {}", super::api::ago(now_x, s)) },
                    if seen == 0 { "Not heard from yet.".to_string() } else { format!("Last heard {}.", super::api::ago(now_x, seen)) })); }
            ms.push(row);
        }
        let label_of: HashMap<String, (String, String)> = ms.iter().filter(|m| !gs(m, "thread").is_empty()).map(|m| (gs(m, "thread").to_string(), (gs(m, "name").to_string(), gs(m, "machine").to_string()))).collect();
        // a copy reads the home's own lines about the members from its side: its members bare, the home's `name@<home>`
        let x_names: Option<(String, Vec<String>, Vec<String>)> = home.as_deref().map(|h| {
            let hn = self.x_machine(h);
            let mut mine: Vec<String> = label_of.values().filter(|(_, m)| m.is_empty()).map(|(n, _)| n.clone()).collect();
            let mut theirs: Vec<String> = label_of.values().filter(|(_, m)| *m == hn).map(|(n, _)| n.clone()).collect();
            mine.sort_unstable();
            theirs.sort_unstable();
            (hn, mine, theirs)
        });
        let store_id = self.hub.store.instance_id();
        let is_far_room = room.contains('~');

        // Fast path for `BoardMode::RoomPage`: reuse cached rendered posts (and refresh only changed `ago` strings),
        // avoiding `read_room_events`, per-post `Value` clones, and `room_images` formatting on steady-state ticks.
        let room_page_key: Option<(u64, SwarmRoomPostsKey)> = match mode {
            BoardMode::RoomPage { now } if since.is_empty() && waiting.is_empty() => {
                let mut colors_vec: Vec<(String, String)> = color.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                colors_vec.sort_unstable();
                Some((now, SwarmRoomPostsKey {
                    store_id,
                    room: room.to_string(),
                    limit,
                    lines_len: lines.len(),
                    tail_hash: super::api::tail_lines_hash(&lines, limit),
                    proj_root: proj_root.clone(),
                    home_dir: self.hub.cfg.home.clone(),
                    home: home.clone(),
                    me: me.clone(),
                    colors: colors_vec,
                    x_names: x_names.clone(),
                    is_far_room,
                }))
            }
            _ => None,
        };

        let window = match mode { BoardMode::RoomPage { now } => now, _ => now_x } / LINK_WINDOW_S;
        let cached_deferred = room_page_key.as_ref().and_then(|&(now, ref key)| {
            let names = SWARM_ROOM_POSTS_CACHE.lock().unwrap_or_else(|e| e.into_inner()).iter()
                .find(|e| e.key == *key && e.link_window.is_none_or(|w| w == window))
                .map(|e| Arc::clone(&e.names))?;
            // Resolve names outside the lock, then reuse only the entry we checked.
            if !names.links.current() || names.machines.iter().any(|(link, name)| self.x_machine(link) != *name) {
                return None;
            }
            let mut g = SWARM_ROOM_POSTS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            let pos = g.iter().position(|e| Arc::ptr_eq(&e.names, &names))?;
            let mut entry = g.remove(pos);
            super::api::refresh_posts_ago(&mut entry.posts, &entry.ats, &mut entry.id, &mut entry.eval_now, &mut entry.valid_until, now);
            let out = super::api::DeferredRoomPosts { id: entry.id, is_swarm: true, posts: Arc::clone(&entry.posts) };
            g.push(entry);
            Some(out)
        });

        let (posts_val, deferred_out): (Vec<Value>, Option<super::api::DeferredRoomPosts>) = if let Some(rp) = cached_deferred {
            (Vec::new(), Some(rp))
        } else {
            let raw_posts = self.read_room_events_async(&lines, limit, since).await;
            let complete = room_page_key.is_some() && complete_tail(&lines, limit, &raw_posts);
            // a post held while the swarm was paused and released by a resume after it is no longer held (it was delivered)
            let resumed = raw_posts.iter().rposition(|(_, e)| resumes(e));
            let n_posts = raw_posts.len();
            let proj_hash = hash_str(&proj_root);
            let add_images = |p: &mut Value, attachments: &Value| {
                if !attachments.is_array() { return }
                let paths = crate::files::room_images::paths(&self.hub.cfg.home, room, attachments);
                let images = match mode {
                    BoardMode::RoomPage { .. } => crate::present::thread::images_for_paths(gs(p, "id"), &paths),
                    _ => paths.into_iter().map(Value::String).collect(),
                };
                if !p["images"].is_array() { p["images"] = json!([]) }
                p["images"].as_array_mut().unwrap().extend(images);
                if !for_agent { p["attachments"] = attachments.clone() }
            };
            let mut names = crate::present::reflabel::Seen::default();
            let mut machines = HashMap::new();
            let mut ats: Vec<u64> = if room_page_key.is_some() { Vec::with_capacity(n_posts) } else { Vec::new() };
            let mut link_window = None;
            let mut posts: Vec<Value> = raw_posts.into_iter().enumerate().map(|(i, (line_idx, e_arc))| {
                let e = e_arc.as_ref();
                let guard = e["guard"] == true;
                let raw_held = gs(e, "held");
                let was_released_by_resume = resumed.map_or(false, |at| i < at) && !guard && !raw_held.is_empty() && raw_held != "backstop";
                let held_val = if was_released_by_resume { json!("") } else { e.get("held").cloned().unwrap_or(json!("")) };
                let released_val = was_released_by_resume || e["released"] == true;
                let th = gs(e, "thread");
                let key = if th.is_empty() { String::new() } else { format!("{THREAD}{th}") };
                let mut p = json!({"id":e["id"],"from":e["from"],"thread":th,"color":color.get(&key).cloned().unwrap_or_default(),"text":e["text"],"tags":e.get("tags").cloned().unwrap_or(json!([])),"reply":e.get("reply").cloned().unwrap_or(json!("")),
                    "mentions":e.get("mentions").cloned().unwrap_or(json!([])),"files":e.get("files").cloned().unwrap_or(json!([])),"guard":guard,"held":held_val,"released":released_val,"at":e["at"]});
                if guard { if let Some((hn, mine, theirs)) = &x_names { p["text"] = json!(xswarm::relabel(gs(e, "text"), &me, hn, mine, theirs)); } }
                // a post by a member elsewhere says where it came from: `machine`, and `label` (name@machine)
                if farid::is(th) {
                    let machine = machines.entry(farid::link(th)).or_insert_with_key(|link| self.x_machine(link));
                    p["label"] = json!(xswarm::label(gs(e, "from"), machine));
                    p["machine"] = json!(machine);
                }
                // what a client draws a copy button (and Run in terminal) for: the post's code (md/copy.rs), rendered Markdown blocks, and images for data/1 clients
                match mode {
                    BoardMode::Agent => {
                        let o = p.as_object_mut().unwrap();
                        o.retain(|k, v| !matches!(k.as_str(), "color") && !(v == &json!("") || v == &json!([]) || v == &json!(false)));
                    }
                    BoardMode::Board => {
                        let cached = get_or_render_post(store_id, line_idx, e, &proj_root, proj_hash, is_far_room, false, window);
                        if let Some(c) = &cached.copy { p["copy"] = c.clone(); }
                        if !guard {
                            if let Some(b) = &cached.blocks { p["blocks"] = b.clone(); }
                            if let Some(imgs) = &cached.mimg_paths { p["images"] = imgs.clone(); }
                        }
                    }
                    BoardMode::RoomPage { now } => {
                        let cached = get_or_render_post(store_id, line_idx, e, &proj_root, proj_hash, is_far_room, true, window);
                        link_window = link_window.or(cached.link_window);
                        if let Some(c) = &cached.copy { p["copy"] = c.clone(); }
                        if !guard {
                            if let Some(b) = &cached.blocks { p["blocks"] = b.clone(); }
                        }
                        let at = e["at"].as_u64().unwrap_or(0);
                        if room_page_key.is_some() { ats.push(at); }
                        p["ago"] = json!(super::api::ago(now, at));
                        p["mine"] = json!(e["from"] == "you" && !guard);
                        if !guard {
                            if i + 30 >= n_posts {
                                if let Some(imgs) = &cached.thread_images { p["images"] = imgs.clone(); }
                            }
                            if let Some(Some(lf)) = &cached.link_files { p["linkFiles"] = lf.clone(); }
                        }
                    }
                }
                if !guard { add_images(&mut p, &e["attachments"]); }
                // what the post names is shown by its name (present/reflabel.rs); an agent's read keeps the ids
                if !guard && !matches!(mode, BoardMode::Agent) {
                    if let Some(b) = p.get_mut("blocks").and_then(Value::as_array_mut) { crate::present::reflabel::apply_now(b, th, gs(e, "text"), &mut names) }
                    crate::present::reflabel::with_links(&mut p, th, &mut names);
                }
                p
            }).collect();
            // the posts made here that wait for the swarm's home (it is away): shown last, as waiting, until the home has logged them
            for (msg, rec) in &waiting {
                let th = gs(rec, "thread"); let key = if th.is_empty() { String::new() } else { format!("{THREAD}{th}") };
                let from = if th.is_empty() { "you".to_string() } else { label_of.get(th).map(|x| x.0.clone()).unwrap_or_else(|| "peer".into()) };
                let mut p = json!({"id":msg,"from":from,"thread":th,"color":color.get(&key).cloned().unwrap_or_default(),"text":rec["args"]["text"],"tags":rec["args"].get("tags").cloned().unwrap_or(json!([])),"reply":rec["args"].get("reply").cloned().unwrap_or(json!("")),
                    "mentions":[],"files":rec["args"].get("files").cloned().unwrap_or(json!([])),"guard":false,"held":"","released":false,"at":rec["at"],"pending":true,
                    "pendingSay":format!("Waiting for {}", home.as_deref().map(|h| self.x_machine(h)).unwrap_or_default())});
                match mode { BoardMode::Agent => { let o = p.as_object_mut().unwrap(); o.retain(|k, v| !matches!(k.as_str(), "color") && !(v == &json!("") || v == &json!([]) || v == &json!(false))); }
                    BoardMode::RoomPage { now } => { p["ago"] = json!(super::api::ago(now, rec["at"].as_u64().unwrap_or(now))); p["mine"] = json!(th.is_empty()); }
                    BoardMode::Board => {} }
                add_images(&mut p, &rec["args"]["attachments"]);
                posts.push(p);
            }
            if let Some((now, key)) = room_page_key {
                let valid_until = ats.iter().fold(u64::MAX, |acc, &at| acc.min(super::api::ago_next_change(now, at)));
                let posts_arc = Arc::new(Value::Array(posts));
                let id = super::api::next_room_posts_id();
                if complete {
                    let mut g = SWARM_ROOM_POSTS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
                    g.retain(|e| e.key != key);
                    if g.len() >= SWARM_ROOM_POSTS_CACHE_CAP { g.remove(0); }
                    g.push(SwarmRoomPostsCached {
                        link_window,
                        key,
                        id,
                        posts: Arc::clone(&posts_arc),
                        ats,
                        eval_now: now,
                        valid_until,
                        names: Arc::new(SwarmPostNames { links: names, machines }),
                    });
                }
                (Vec::new(), Some(super::api::DeferredRoomPosts { id, is_swarm: true, posts: posts_arc }))
            } else {
                (posts, None)
            }
        };
        // a claim says whose it is and where that member runs; one that waits names who holds its file; one whose holder's machine is out of reach says so
        let held_by: Vec<(String, String)> = cl.iter().filter(|(_, c)| c["state"] == "held").flat_map(|(_, c)| { let th = gs(c, "thread").to_string(); c["files"].as_array().into_iter().flatten().filter_map(Value::as_str).map(move |f| (f.to_string(), th.clone())).collect::<Vec<_>>() }).collect();
        let claims: Vec<Value> = cl.into_iter().map(|(p, c)| { let th = gs(&c, "thread"); let (nm, machine) = label_of.get(th).cloned().unwrap_or_else(|| ("peer".into(), mach_of(th)));
            let mut v = json!({"post":p,"thread":c["thread"],"files":c["files"],"state":c["state"],"name":nm,"machine":machine,"label":xswarm::label(&nm, &machine)});
            if farid::is(th) { let re = self.x_member_reach(home.as_deref(), th, now_x); v["reach"] = json!(re.word());
                if !re.up() { v["say"] = json!(format!("out of reach {}, let go after {} min", xswarm::away_for(now_x.saturating_sub(re.since())), crate::agents::locks::FAR_LEASE / 60)) } }
            if c["state"] == "waiting" { let holder = c["files"].as_array().into_iter().flatten().filter_map(Value::as_str).find_map(|f| held_by.iter().find(|(hf, ht)| hf == f && ht != th).map(|(_, ht)| ht.clone()));
                if let Some(h) = holder { let (hn, hm) = label_of.get(&h).cloned().unwrap_or_else(|| ("peer".into(), mach_of(&h))); v["holder"] = json!(xswarm::label(&hn, &hm)) } }
            v }).collect();
        let sync = self.x_board(home.as_deref(), &r, waiting.len(), now_x);
        // in a swarm across machines each claim says in one line whose it is, or whom it waits for, and what is wrong with its holder's machine
        let claims: Vec<Value> = if sync.is_null() { claims } else { claims.into_iter().map(|mut v| {
            let base = if v["state"] == "waiting" { match v["holder"].as_str() { Some(h) => format!("waiting for {h}"), None => "waiting".to_string() } } else { format!("held by {}", gs(&v, "label")) };
            v["line"] = json!(match v["say"].as_str() { Some(say) => format!("{base} · {say}"), None => base }); v }).collect() };
        // what it wants of the person, as its row in Needs you says it (present/swarm_need.rs)
        let need_now = { let ms: Vec<need::Member> = ms.iter().filter(|m| !gs(m, "thread").is_empty()).map(|m| need::Member { thread: gs(m, "thread"), name: gs(m, "name"), provider: gs(m, "provider"), failed: m["state"] == "failed", asking: m["state"] == "waiting" }).collect();
            need::of(&r.state, &r.reason, &need_rec, &ms).map_or(Value::Null, |n| n.json("", &r.id)) };
        let _ = HashSet::<()>::new;
        let mut out = json!({"room":{"id":r.id,"name":r.name,"kind":r.kind,"project":r.project,"goal":r.goal,"state":if r.state.is_empty() { "active" } else { r.state.as_str() },"reason":r.reason,"by":r.by,"budget":r.budget,"used":used,"need":need_now},
            "members":ms,"posts":posts_val,"claims":claims});
        // a swarm that spans machines (absent for one that does not): which, whether each answers, what waits (bots/xswarm.rs `x_board`)
        if !sync.is_null() { self.x_spans(); out["room"]["sync"] = sync }
        // where a member may be added (absent with no machine linked): on a copy, here or on the swarm's home; each says whether it answers
        if for_agent { for_agents(&mut out) }
        if !r.ended() && !for_agent {
            let ms: Vec<Value> = self.x_machines(now_x).into_iter().filter(|m| home.as_deref().map_or(true, |h| m["link"] == h)).collect();
            if !ms.is_empty() { out["room"]["places"] = json!(xswarm::places(&ms)); out["room"]["machines"] = json!(ms) }
        }
        (out, deferred_out)
    }
    /// The swarms of a project (all with ""), newest first: the sidebar's rows and swarm.list.
    pub async fn swarm_list(&self, project: &str) -> Vec<Value> {
        let (settings, mut v): (crate::ckpt::DiskMap, Vec<Room>) = {
            let w = self.world_read().await;
            let rs = w.rooms.values()
                .filter(|r| !r.deleted && r.swarm() && (project.is_empty() || r.project == project))
                .cloned()
                .collect();
            (w.settings.clone(), rs)
        };
        v.sort_by(|a, b| b.created.cmp(&a.created).then(b.id.cmp(&a.id)));
        let now = now_s();
        v.into_iter().map(|r| { let mut row = json!({"id":r.id,"name":r.name,"project":r.project,"goal":r.goal,"state":if r.state.is_empty() { "active" } else { r.state.as_str() },"reason":r.reason,"members":r.threads().len(),"last":r.last});
            // a swarm that spans machines: the others' names, how many members run elsewhere, and whether they answer (`sync`: live, reconnecting, offline)
            let home = settings.get(&format!("room.home.{}", r.id)).filter(|s| !s.is_empty()).map(|s| s.into_owned());
            let sync = self.x_board(home.as_deref(), &r, 0, now);
            if !sync.is_null() { self.x_spans(); let names: Vec<String> = match &home { Some(h) => vec![self.x_machine(h)], None => xswarm::links_of(&r).iter().map(|l| self.x_machine(l)).collect() };
                row["machines"] = json!(names); row["remote"] = json!(r.threads().iter().filter(|t| farid::is(t)).count()); row["sync"] = sync["state"].clone();
                if let Some(h) = &home { row["home"] = json!(self.x_machine(h)) }
                // the row's one line of it, as the sidebar says it: "2 on Desk", "home: Bench", and what is wrong with reaching them
                let mut by: Vec<(String, usize)> = vec![];
                for t in r.threads().iter().filter(|t| farid::is(t)) { let n = self.x_machine(&farid::link(t)); match by.iter_mut().find(|x| x.0 == n) { Some(x) => x.1 += 1, None => by.push((n, 1)) } }
                let base = match &home { Some(h) => format!("home: {}", self.x_machine(h)), None => by.iter().map(|(n, k)| format!("{k} on {n}")).collect::<Vec<_>>().join(", ") };
                row["spans"] = json!(match gs(&sync, "state") { "offline" => format!("{base} · offline"), "reconnecting" => format!("{base} · reconnecting…"), _ => base }); }
            row }).collect()
    }
}

/// Snapshot extracted from `World` for `Bots::board_from`.
pub(super) struct BoardSnap {
    pub(super) r: Room,
    pub(super) members: Vec<(String, String, Value)>,
    pub(super) lines: Vec<usize>,
    pub(super) cl: Vec<(String, Value)>,
    pub(super) need_rec: Value,
    pub(super) proj_root: String,
    pub(super) used: super::gate::Budget,
    /// the link to the swarm's home when this machine holds a copy of it, and the posts made here that wait for that machine
    pub(super) home: Option<String>,
    pub(super) waiting: Vec<(String, Value)>,
    /// a copy: this machine as the swarm's home calls it (`xswarm::relabel`)
    pub(super) me: String,
}

/// The member spec of an `add` that names an existing thread: `member: {thread, role?}`, or `thread` beside `role` (or beside a member that gives only
/// the role). None: a new member's.
fn adopt_member(a: &Value) -> Option<Value> {
    let has = |v: &Value| !matches!(v.get("thread"), None | Some(Value::Null)) && v["thread"] != "";
    let m = a.get("member").filter(|m| m.is_object());
    if let Some(m) = m.filter(|m| has(m)) { return Some(m.clone()) }
    if !has(a) { return None }
    let mut out = m.cloned().unwrap_or_else(|| { let mut o = json!({"role":a["member"].as_str().unwrap_or("")}); for k in ["role", "provider", "machine", "project"] { if !gs(a, k).is_empty() { o[k] = a[k].clone() } } o });
    out["thread"] = a["thread"].clone(); Some(out)
}
/// an answer's row for a member: an existing thread says so, with the agent it keeps
fn with_adopted(mut row: Value, a: Option<&adopt::Adopted>) -> Value { if let Some(a) = a { row["adopted"] = json!(true); row["provider"] = json!(a.info.provider); row["model"] = json!(a.info.model) } row }
/// a room's id in what a client calls it: a row's id may carry its hub ("<hub>|<room>")
fn room_word<'a>(w: &World, room: &'a str) -> &'a str { match room.rsplit_once('|') { Some((_, id)) if !w.rooms.contains_key(room) && w.rooms.contains_key(id) => id, _ => room } }

/// a thread's room by id or name (one it is a member of); a name two of its rooms have is the one still going
fn thread_room<'a>(w: &'a World, thread: &str, room: &str) -> Option<&'a Room> {
    let key = format!("{THREAD}{thread}");
    let mine: Vec<&Room> = w.rooms.values().filter(|r| !r.deleted && r.members.contains(&key)).collect();
    // (a thread that was in a swarm before has that board too: with no room named, the live one is meant)
    if room.is_empty() { let live: Vec<&Room> = mine.iter().filter(|r| !r.ended()).copied().collect(); return match (live.as_slice(), mine.as_slice()) { ([r], _) | ([], [r]) => Some(r), _ => None } }
    mine.iter().find(|r| r.id == room).or_else(|| mine.iter().filter(|r| r.name.eq_ignore_ascii_case(room)).min_by_key(|r| (r.ended(), std::cmp::Reverse(r.created)))).copied()
}

/// The tool definitions: swarm_create and swarm_control for every thread; room_post and room_read (tools.json's, extended) for a member thread.
pub fn defs() -> Vec<Value> {
    serde_json::from_value(json!([
        {"name":"swarm_create","description":"Start a swarm: a group of peer threads (any providers and models) that work on one goal together with no lead, talking on one shared board (a permanent room the person sees). Each member starts with a brief that says it is one of N equals, to post ideas, critiques and claims on the board, build on the others' and claim work before doing it. Members' turns are woken by new posts, batched; guards pause the swarm when it loops, chatters without progress, goes idle or uses up its budget. You hear when it pauses or ends: any member or the person posts a synthesis, which is reported to you. A member may be an existing thread: {thread: its id} joins as it is, with its conversation, session and folder (\"make this thread a swarm\": members [{thread: \"self\"}, ...]); prefer that to a new thread that would have to be told what one already knows. Only when the person asks for a swarm, or several minds on one problem clearly help.","inputSchema":{"type":"object","properties":{
            "project":{"type":"string","description":"The project's name or id (default: the existing threads' own, else this thread's; bots must give one)."},
            "topic":{"type":"string","description":"The swarm's name, a few words."},
            "goal":{"type":"string","description":"What it is to achieve, in a line."},
            "members":{"type":"array","description":format!("2 to {MAX_MEMBERS} members, each a new thread ({{provider, model?, role?, ...}}) or an existing one ({{thread, role?}}), in any mix."),"minItems":2,"maxItems":MAX_MEMBERS,"items":{"type":"object","properties":{"thread":{"type":"string","description":"An existing thread's id (thread_list; <link>~<id> on another machine; \"self\": this thread) that joins instead of a new one. It keeps its provider, model, history and folder, so give only role with it. It must be of the swarm's project, not archived, not a bot's, and in no other live swarm. A running turn is not cut short."},"provider":{"type":"string","description":"A new member's agent (required without thread): claude, codex, antigravity, grok, opencode, pi, omp, muse, deepseek"},"model":{"type":"string"},"role":{"type":"string","description":"A hint of its strength (its name on the board comes from it)."},"account":{"type":"string"},
                "machine":{"type":"string","description":"Honor ~machine and machine_route. Otherwise you may spread members across suitable online peers (check machine_list first). Use a name or link id, omit for local. Shown as name@machine."},
                "project":{"type":"string","description":"With machine: the project there, when it is not the same project (matched by its git remote, then its name)."}}}},
            "seed":{"type":"string","description":"The first message every member gets after the brief: the problem, its context, paths."},
            "budget":{"type":"object","description":"Optional limits: posts, turns, tokens (defaults 300, max(120, 2 × members + 1), 4000000; 0 = unlimited; all unlimited when limits.budgets is off).","properties":{"posts":{"type":"number"},"turns":{"type":"number"},"tokens":{"type":"number"}}}},"required":["topic","members"]}},
        {"name":"swarm_control","description":"For the swarm's starter acting for the person: pause, resume, stop it, add a member (a new thread, or an existing one with its context) or remove one, or change its budget. An existing thread that is removed goes on as an ordinary thread with its whole history. Members cannot control it; they post on the board.","inputSchema":{"type":"object","properties":{
            "room":{"type":"string","description":"The swarm's room id or name."},
            "action":{"type":"string","enum":["pause","resume","raise","stop","add","remove","budget","signin","retry","move"]},
            "thread":{"type":"string","description":"add: an existing thread's id (or \"self\"; <link>~<id> on another machine) that joins as it is, instead of a new member. remove, retry, move, signin: the member's thread (remove also takes member: its name). raise: the budget part that ran out half again, then resume; move: a Claude member takes a failed member's part."},
            "role":{"type":"string","description":"add with thread: its part, which names it on the board (default: its model's name)."},
            "member":{"description":"add: {thread, role?} for an existing thread, or a new one {provider, model?, role?, account?, machine?, project?} (machine: one of the person's linked machines, from machine_list); remove: the member's name."},
            "budget":{"type":"object","properties":{"posts":{"type":"number"},"turns":{"type":"number"},"tokens":{"type":"number"}}}},"required":["room","action"]}}
    ])).unwrap()
}
pub fn room_defs() -> Vec<Value> { super::tools::defs().into_iter().filter(|d| matches!(d["name"].as_str(), Some("room_post") | Some("room_read"))).collect() }

// ---- the clients' requests ----
struct SwarmRpc(Arc<Bots>);
fn ok(id: &Value, r: Value) -> Vec<Value> { vec![json!({"t":"reply","id":id,"ok":true,"result":r})] }
fn err(id: &Value, e: &str) -> Vec<Value> { vec![json!({"t":"reply","id":id,"ok":false,"error":e})] }
impl RpcHandler for SwarmRpc {
    fn methods(&self) -> &'static [&'static str] { &["swarm.create", "swarm.get", "swarm.list", "swarm.post", "swarm.act"] }
    fn call<'a>(&'a self, _hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move { let b = &self.0;
            match method {
                "swarm.create" => { let (o, r) = b.swarm_create("", p).await; if o { ok(id, r) } else { err(id, r["error"].as_str().unwrap_or("")) } }
                "swarm.get" => match b.board(gs(p, "room"), gs(p, "since"), p.get("limit").and_then(Value::as_u64).unwrap_or(200).clamp(1, 500) as usize, false).await { Some(v) => ok(id, v), None => err(id, "no such room") },
                // (`machines`: where a new swarm's member may run, for the New swarm sheet; empty with no machine linked)
                "swarm.list" => ok(id, json!({"swarms":b.swarm_list(gs(p, "project")).await,"machines":xswarm::places(&b.x_machines(now_s()))})),
                "swarm.post" => { let mut q = json!({"room":gs(p, "room"),"text":gs(p, "text")}); for k in ["tags","attachments"] { if let Some(v) = p.get(k) { q[k] = v.clone() } } if !gs(p, "msg").is_empty() { q["msg"] = p["msg"].clone() }
                    let r = b.post_person(&q).await; match r { Ok(()) => ok(id, json!({})), Err(e) => err(id, &e) } }
                "swarm.act" => { let (o, r) = b.swarm_control("", p).await; if o { ok(id, r) } else { err(id, r["error"].as_str().unwrap_or("")) } }
                _ => err(id, "unknown method"),
            }
        })
    }
}

#[cfg(test)]
mod off_lock_tests {
    use super::*;

    #[test]
    fn off_lock_settings_helpers_match_world_wrappers() {
        let mut w = World::default();
        w.room_used.insert("r1".into(), Budget { posts: 3, turns: 5, tokens: 1000 });
        w.settings.insert("room.xused.r1.peerA".into(), json!({"turns": 2, "tokens": 500}).to_string());
        w.settings.insert("room.xused.r1.peerB".into(), json!({"turns": 4, "tokens": 750}).to_string());
        w.settings.insert(crate::agents::budget::ENABLED_KEY.into(), "off".into());
        w.settings.insert(need::key("r1"), json!({"for": "person", "part": "turns"}).to_string());

        let snap = w.settings.clone();
        let u_world = xswarm::used_all(&w, "r1");
        let u_off = xswarm::used_all_with_settings(w.room_used.get("r1").copied().unwrap_or_default(), &snap, "r1");
        assert_eq!(u_world.posts, u_off.posts);
        assert_eq!(u_world.turns, u_off.turns);
        assert_eq!(u_world.tokens, u_off.tokens);
        assert_eq!(u_off.turns, 11);
        assert_eq!(u_off.tokens, 2250);

        assert_eq!(budgets_on(&w), budgets_on_settings(&snap));
        assert!(!budgets_on_settings(&snap));
        assert_eq!(need_rec(&w, "r1"), need_rec_settings(&snap, "r1"));
    }
}
