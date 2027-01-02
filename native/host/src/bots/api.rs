//! What other modules ask the bots lane (the session actor for a view whose target is a bot). Free functions over the hub: they find the
//! `Bots` started on it (`start` registers it) and answer from its world. Not started (a test hub): nothing known.
use super::rpc::Bots;
use crate::hub::Hub;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex, Weak};

static REG: Mutex<Vec<(usize, Weak<Bots>)>> = Mutex::new(Vec::new());
/// Called by `Bots::start_with`: the hub's bots, found again by `of`.
pub(super) fn register(hub: &Arc<Hub>, b: &Arc<Bots>) {
    let mut r = REG.lock().unwrap(); r.retain(|(_, w)| w.strong_count() > 0); r.push((Arc::as_ptr(hub) as usize, Arc::downgrade(b)));
}
/// the bots lane started on this hub
pub fn of(hub: &Arc<Hub>) -> Option<Arc<Bots>> { of_ptr(hub) }
pub(crate) fn of_ptr(hub: &Hub) -> Option<Arc<Bots>> { let p = std::ptr::from_ref(hub) as usize; REG.lock().unwrap().iter().find(|(k, _)| *k == p).and_then(|(_, w)| w.upgrade()) }

/// `U.Bots.chat.of(st, id, B.Bot.thread(bot))`: the thread a bot's Chat tab shows (its own; the uberbot's is where the conversation runs now,
/// `Ub.chat`: this machine's while it holds the lease or no other machine's thread is known).
/// None for a bot that is not known.
pub async fn chat_thread(hub: &Arc<Hub>, bot: &str) -> Option<String> {
    // a bot of a linked machine: its own thread there, as the mirror names it
    if bot.contains('~') { let mut th = None; on_far(hub, &crate::net::far::link(bot), |_, w| th = w.bot(bot).filter(|b| !b.deleted).map(|b| b.thread.clone())); return th.filter(|t| crate::net::far::is(t)) }
    let b = of(hub)?; let w = b.world_read().await;
    let own = w.bot(bot).map(|b| b.thread.clone()).unwrap_or_default();
    let th = if w.uber_is(bot) { w.ub_chat() } else { own };
    (!th.is_empty()).then_some(th)
}

/// BU.tabs.mail, BU.nav.tabs: a bot's tabs; the uberbot's bar folds Status under Mailroom, Tasks under Browser and Hooks under Settings
const TABS: [&str; 9] = ["chat", "mail", "space", "browser", "tasks", "memory", "routines", "hooks", "settings"];
const UBER_TABS: [&str; 7] = ["chat", "mail", "space", "browser", "memory", "routines", "settings"];
/// BU.tab.label
fn label(t: &str) -> &'static str { match t { "chat" => "Chat", "mail" => "Mailroom", "status" => "Status", "space" => "Space", "browser" => "Browser", "tasks" => "Tasks", "memory" => "Memory", "routines" => "Routines", "hooks" => "Webhooks", _ => "Settings" } }
fn tabs_json(ts: &[&str]) -> Vec<Value> { ts.iter().map(|t| json!({"id":t,"label":label(t)})).collect() }
/// BU.nav.parent
fn nav_parent(folded: bool, t: &str) -> &str { if !folded { return t } match t { "status" => "mail", "tasks" => "browser", "hooks" => "settings", _ => t } }
/// BU.nav.sections: folded child sub-tabs under the active parent (the parent stays in row 1)
fn nav_sections(folded: bool, parent: &str) -> &'static [&'static str] { if !folded { return &[] } match parent { "mail" => &["status"], "browser" => &["tasks"], "settings" => &["hooks"], _ => &[] } }
/// What the Memory tab carries in a view: `shown` and `overlay` both carry it, a reply over REPLY_BYTES is refused by the client, and an uberbot's memories can be many times that
const MEMORY_BYTES: usize = 64 * 1024;
/// Where each page of the Memory tab starts: whole memories up to MEMORY_BYTES a page (one bigger than a page stands alone).
fn memory_pages(sizes: impl Iterator<Item = usize>) -> Vec<usize> {
    let (mut starts, mut left) = (vec![0usize], MEMORY_BYTES);
    for (i, n) in sizes.enumerate() { if n > left && i > *starts.last().unwrap() { starts.push(i); left = MEMORY_BYTES } left = left.saturating_sub(n) }
    starts
}
/// A routine row's last run, for the person who pressed Run or waits for the next: "ran just now", "ran 5m ago"; empty when it never ran.
pub(crate) fn ran_text(now: u64, last: u64) -> String { if last == 0 { String::new() } else { format!("ran {}", ago(now, last)) } }
/// How long after a routine fired a running turn of its bot is taken as that routine's run (the plane's rows too).
pub(crate) const ROUTINE_RUN_WINDOW: u64 = 900;
/// Whether a routine that last fired at `last` is running now: its bot's turn runs and it fired within the window.
pub(crate) fn routine_running(turn_running: bool, last: u64, now: u64) -> bool { turn_running && last > 0 && now <= last + ROUTINE_RUN_WINDOW }
/// Whether the hub's folded state has `thread`'s turn running.
pub(crate) fn turn_running(thread: &str) -> bool {
    !thread.is_empty() && crate::statehost::policies().and_then(|p| p.with_state(|st| st.threads.get(thread).map(|t| t.turn == crate::state::Turn::Running))).flatten().unwrap_or(false)
}
pub(super) fn ago(now: u64, at: u64) -> String { if at == 0 { return "never".into() } let s = now.saturating_sub(at); if s < 60 { "just now".into() } else if s < 3600 { format!("{}m ago", s / 60) } else if s < 86400 { format!("{}h ago", s / 3600) } else { format!("{}d ago", s / 86400) } }

/// Smallest timestamp `t > now` at which `ago(t, at) != ago(now, at)`, or `u64::MAX` when invariant.
pub(super) fn ago_next_change(now: u64, at: u64) -> u64 {
    if at == 0 { return u64::MAX; }
    if now < at { return at.saturating_add(60); }
    let s = now - at;
    if s < 60 {
        at.saturating_add(60)
    } else if s < 3600 {
        at.saturating_add((s / 60 + 1).saturating_mul(60))
    } else if s < 86400 {
        at.saturating_add((s / 3600 + 1).saturating_mul(3600))
    } else {
        at.saturating_add((s / 86400 + 1).saturating_mul(86400))
    }
}

pub(super) fn next_room_posts_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

pub(super) fn tail_lines_hash(lines: &[usize], limit: usize) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let start = lines.len().saturating_sub(limit);
    lines[start..].hash(&mut h);
    h.finish()
}

/// Refresh only the `ago` fields of cached room posts that crossed a boundary at `now`.
/// Fast path when `now >= *eval_now && now < *valid_until` does zero work and zero allocations.
pub(super) fn refresh_posts_ago(
    posts: &mut Arc<Value>,
    ats: &[u64],
    id: &mut u64,
    eval_now: &mut u64,
    valid_until: &mut u64,
    now: u64,
) {
    if now >= *eval_now && now < *valid_until {
        return;
    }
    let mut new_valid = u64::MAX;
    let mut changes: Vec<(usize, String)> = Vec::new();
    if let Some(arr) = posts.as_array() {
        for (i, &at) in ats.iter().enumerate() {
            new_valid = new_valid.min(ago_next_change(now, at));
            let next_ago = ago(now, at);
            if arr.get(i).and_then(|p| p.get("ago")).and_then(Value::as_str) != Some(next_ago.as_str()) {
                changes.push((i, next_ago));
            }
        }
    }
    if !changes.is_empty() {
        let mut cloned = (**posts).clone();
        if let Some(arr) = cloned.as_array_mut() {
            for (i, next_ago) in changes {
                if let Some(obj) = arr.get_mut(i).and_then(Value::as_object_mut) {
                    obj.insert("ago".into(), Value::String(next_ago));
                }
            }
        }
        *posts = Arc::new(cloned);
        *id = next_room_posts_id();
    }
    *eval_now = now;
    *valid_until = new_valid;
}

/// Shared, cached room/swarm `posts` array carried alongside `SentPicture` so steady-state
/// `view.update` ticks avoid cloning and deep-diffing up to 200 rendered Markdown post trees.
#[derive(Clone, Debug)]
pub struct DeferredRoomPosts {
    pub id: u64,
    pub is_swarm: bool,
    pub posts: Arc<Value>,
}

impl DeferredRoomPosts {
    pub fn hydrate_shown_in_place(&self, shown: &mut serde_json::Map<String, Value>) {
        if let Some(bot) = shown.get_mut("bot").and_then(Value::as_object_mut) {
            if self.is_swarm {
                if let Some(sw) = bot.get_mut("swarm").and_then(Value::as_object_mut) {
                    sw.insert("posts".into(), self.posts.as_ref().clone());
                }
            } else {
                bot.insert("posts".into(), self.posts.as_ref().clone());
            }
        }
    }

    pub fn hydrate_bot_clone(&self, bot: &serde_json::Map<String, Value>) -> Value {
        let mut out = serde_json::Map::with_capacity(bot.len());
        for (k, v) in bot {
            if !self.is_swarm && k == "posts" {
                out.insert(k.clone(), self.posts.as_ref().clone());
            } else if self.is_swarm && k == "swarm" {
                if let Some(sw) = v.as_object() {
                    out.insert(k.clone(), self.hydrate_swarm_clone(sw));
                } else {
                    out.insert(k.clone(), v.clone());
                }
            } else {
                out.insert(k.clone(), v.clone());
            }
        }
        Value::Object(out)
    }

    pub fn hydrate_swarm_clone(&self, swarm: &serde_json::Map<String, Value>) -> Value {
        let mut out = serde_json::Map::with_capacity(swarm.len());
        for (k, v) in swarm {
            if self.is_swarm && k == "posts" {
                out.insert(k.clone(), self.posts.as_ref().clone());
            } else {
                out.insert(k.clone(), v.clone());
            }
        }
        Value::Object(out)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct NonSwarmPostsKey {
    store_id: u64,
    room: String,
    limit: usize,
    lines_len: usize,
    tail_hash: u64,
    home_dir: std::path::PathBuf,
}

struct NonSwarmPostsCached {
    key: NonSwarmPostsKey,
    id: u64,
    posts: Arc<Value>,
    ats: Vec<u64>,
    eval_now: u64,
    valid_until: u64,
    /// what the posts' links were called; a rename renders them again
    names: Arc<crate::present::reflabel::Seen>,
}

const ROOM_PAGE_POSTS_CACHE_CAP: usize = 16;
static NON_SWARM_ROOM_POSTS_CACHE: Mutex<Vec<NonSwarmPostsCached>> = Mutex::new(Vec::new());

/// MBots.bot.m for a bot here, without what the presenter adds from its own state (mood, note): its header, tabs and the page of `tab` (BU.tab.of: the tab asked for when the bot has it, else Chat).
/// `chat` is the thread its Chat shows. None for a bot that is not known; one of a linked machine is read from its mirror (`far_page`).
#[cfg(test)]
pub async fn page(hub: &Arc<Hub>, bot: &str, tab: &str, now: u64) -> Option<Value> { page_from(hub, bot, tab, now, 0).await }
/// `from`: the first memory of the Memory tab's page (an index the page boundaries gave: `memoryNext` and `memoryPrev` of the reply; any other number is rounded down to a boundary).
#[cfg(test)]
pub async fn page_from(hub: &Arc<Hub>, bot: &str, tab: &str, now: u64, from: usize) -> Option<Value> {
    bot_view_from(hub, bot, tab, now, from).await.1
}

/// Combined `chat_thread` + `page_from` in a single `bots.world_read()` acquisition for `view.open` / `view.update`.
pub async fn bot_view_from(hub: &Arc<Hub>, bot: &str, tab: &str, now: u64, from: usize) -> (Option<String>, Option<Value>) {
    if bot.contains('~') {
        let link = crate::net::far::link(bot);
        let uber = far_uber(hub).await == bot;
        let (mut th, mut v) = (None, None);
        on_far(hub, &link, |mark, w| {
            th = w.bot(bot).filter(|b| !b.deleted).map(|b| b.thread.clone());
            v = far_page(w, bot, tab, now, from, uber, mark);
        });
        return (th.filter(|t| crate::net::far::is(t)), v);
    }
    let Some(b) = of(hub) else { return (None, None) };
    let w = b.world_read().await;
    let own = w.bot(bot).map(|b| b.thread.clone()).unwrap_or_default();
    let uber = w.uber_is(bot);
    let chat = if uber { w.ub_chat() } else { own };
    let chat_th = (!chat.is_empty()).then(|| chat.clone());
    let Some(me) = w.bot(bot).filter(|b| !b.deleted).cloned() else { return (chat_th, None) };
    let tabs: &[&str] = if uber { &UBER_TABS } else { &TABS };
    let on = if tabs.contains(&nav_parent(uber, tab)) { tab } else { "chat" };
    let parent = nav_parent(uber, on);
    let mut v = json!({"kind":"bot","id":bot,"name":me.name,"title":me.name,"look":me.look,"color":me.color,"auto":me.auto,"tab":on,"navTab":parent,"tabs":tabs_json(tabs),"subtabs":tabs_json(nav_sections(uber, parent)),"edit":true,"uber":uber,"chat":chat});
    // Delete bot: any bot of this hub but the uberbot (it is taken back first); the clients ask before they send it
    if !uber { v["delete"] = json!({"label":"Delete bot","action":"bot-delete","value":bot,"ask":delete_ask(&me.name)}); }
    // Settings: its name and cat, the control setup's Meet your bots draws (present/onboard_uber.rs), its presses `bot-cat` (present/screen.rs)
    if on == "settings" { v["catpick"] = crate::present::onboard_uber::cat_row(&format!("bcn.{bot}"), &format!("bcc.{bot}"), &me.name, "", (!me.auto).then_some(me.look), &me.color, "bot-cat", Some("Save name"), ""); }
    // Routines tab: snapshot cheap Arc `DiskMap` + bot routines and drop `bots.world` BEFORE
    // running `Zones::rule` DiskMap preads, cron schedule evaluation, and `turn_running` (`state.read`).
    if on == "routines" {
        let settings = w.settings.clone();
        let mut rs: Vec<super::world::Routine> = w.routines.values().filter(|r| r.bot == bot && !r.deleted).cloned().collect();
        drop(w);
        rs.sort_by(|a, c| a.id.cmp(&c.id));
        let z = super::clock::Zones { settings: &settings };
        let busy = if !uber { turn_running(&me.thread) } else { false };
        v["routines"] = rs.iter().map(|r| {
            let s = super::sched_text::row(&z, r, now);
            let mut row = json!({"id":r.id,"name":r.name,"cron":r.cron,"when":s.when,"prompt":r.prompt,"on":r.on,"last":ago(now, r.last),"ran":ran_text(now, r.last),"kind":s.kind,"label":s.when,"next":s.next_text,"rel":s.rel,"done":s.done});
            // Only a local row offers another run. Bind both clicks to the same firing.
            if r.done && r.once > 0 { row["again"] = json!(format!("{}:{}", r.last, r.id)); }
            if !uber {
                row["running"] = json!(routine_running(busy, r.last, now));
            }
            row
        }).collect();
        return (chat_th, Some(v));
    }
    if on == "memory" {
        let mut ms: Vec<super::world::Mem> = w.mems.values().filter(|m| m.bot == bot).cloned().collect();
        drop(w);
        ms.sort_by(|a, c| c.updated.cmp(&a.updated).then_with(|| a.key.cmp(&c.key)));
        let starts = memory_pages(ms.iter().map(|m| m.text.len() + m.key.len() + 96));
        let at = starts.iter().rposition(|s| *s <= from).unwrap_or(0); let first = starts.get(at).copied().unwrap_or(0);
        let end = starts.get(at + 1).copied().unwrap_or(ms.len());
        let rows: Vec<Value> = ms[first..end].iter().map(|m| json!({"key":m.key,"kind":m.kind,"text":m.text,"tags":m.tags,"updated":ago(now, m.updated)})).collect();
        v["memoryMore"] = json!(ms.len() - end); v["memoryFrom"] = json!(first); v["memoryTotal"] = json!(ms.len()); v["memory"] = Value::Array(rows);
        if end < ms.len() { v["memoryNext"] = json!(end) }
        if at > 0 { v["memoryPrev"] = json!(starts[at - 1]) }
        return (chat_th, Some(v));
    }
    if on == "space" {
        let spec = w.spaces.get(bot).cloned().unwrap_or_default();
        let has_page = w.pages.get(bot).map_or(false, |p| !p.0.is_empty());
        drop(w);
        v["space"] = serde_json::from_str::<Value>(&spec).ok().filter(Value::is_object).unwrap_or(Value::Null);
        v["spacePage"] = json!(has_page);
        return (chat_th, Some(v));
    }
    if on == "settings" {
        // Snapshot cheap Arc `DiskMap` and drop `bots.world` BEFORE reading `recall.bots` / `recall.bot.<bot>` off-lock.
        let settings = w.settings.clone();
        drop(w);
        v["persona"] = json!(me.persona);
        v["mode"] = json!(if super::own::coordinates(settings.get(&super::own::mode_key(bot)).as_deref().unwrap_or(""), uber) { "coordinator" } else { "worker" }); // who does its long work (bots/own.rs)
        v["created"] = json!(ago(now, me.created));
        if settings.get("recall.bots").as_deref() == Some("on") {
            let bot_on = settings.get(&format!("recall.bot.{bot}")).as_deref() != Some("off");
            v["recall"] = json!({"on": bot_on});
            if let Some(rc) = b.recall.get() {
                let (n, lines, left) = rc.stats(&me.thread).await;
                v["recall"]["messages"] = json!(n);
                v["recall"]["lines"] = json!(lines);
                v["recall"]["left"] = json!(left);
                if bot_on && rc.on(&me.thread) {
                    v["recall"]["progress"] = rc.publish(&me.thread, false).await;
                }
            }
        }
        return (chat_th, Some(v));
    }
    if on == "chat" || on == "browser" {
        drop(w);
        return (chat_th, Some(v));
    }
    match on {
        "hooks" => {
            let mut hs: Vec<super::world::Hook> = w.hooks.values().filter(|h| h.bot == bot && !h.revoked).cloned().collect();
            drop(w);
            hs.sort_by(|a, c| a.id.cmp(&c.id));
            v["hooks"] = hs.iter().map(|h| json!({"id":h.id,"name":h.name,"path":format!("/hook/{}", h.id),"count":h.count,"last":ago(now, h.last)})).collect();
        }
        "status" => {
            // the plane as text, what the uberbot's Status tab and plane_read show (Plane.of / Plane.text)
            drop(w);
            v["plane"] = json!(b.plane_text_unlocked(now, false).await);
        }
        "mail" => {
            // Extract owned page data (`ConvPageData` including `want`) + bot name maps under `bots.world`,
            // then drop `w` BEFORE constructing JSON, formatting heads/subjects, or acquiring `state.read`.
            let page = super::mail::requests::list_page(&w, &json!({"bot":bot,"n":40}));
            let bot_names: std::collections::HashMap<String, String> = w.bots.values().map(|b| (b.id.clone(), b.name.clone())).collect();
            let bot_by_thread: std::collections::HashMap<String, String> = w.bots.values()
                .filter(|b| !b.deleted && !b.thread.is_empty())
                .map(|b| (b.thread.clone(), b.name.clone()))
                .collect();
            drop(w);
            let format_rows = |title: &dyn Fn(&str) -> Option<String>| -> Vec<Value> {
                let th_name = |th: &str| bot_by_thread.get(th).cloned().or_else(|| title(th));
                let who = |addr: &str| -> String {
                    if let Some(id) = addr.strip_prefix("bot:") { if let Some(n) = bot_names.get(id) { return n.clone() } }
                    if let Some(th) = addr.strip_prefix("thread:") { if let Some(t) = th_name(th) { return t } }
                    if let Some(r) = addr.strip_prefix("room:") { return format!("#{r}") }
                    if let Some(r) = addr.strip_prefix("routine:") { return r.to_string() }
                    if let Some(h) = addr.strip_prefix("hook:") { return h.to_string() }
                    addr.to_string()
                };
                let head_fmt = |head: &str| -> String {
                    const REF: &str = "backplane://thread/";
                    let mut out = String::new(); let mut rest = head;
                    while let Some(i) = rest.find(REF) {
                        out.push_str(&rest[..i]); let after = &rest[i + REF.len()..];
                        let n = after.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~'))).unwrap_or(after.len());
                        match th_name(&after[..n]) { Some(t) if n > 0 => out.push_str(&t), _ => { out.push_str(REF); out.push_str(&after[..n]); } }
                        rest = &after[n..];
                    }
                    out.push_str(rest); out
                };
                page.rows.iter().map(|c| {
                    let id = c.id.as_str();
                    let kind = if !c.kind.is_empty() { c.kind.as_str() } else { id.split(':').next().unwrap_or("system") };
                    let thread = id.strip_prefix("launch:").unwrap_or("");
                    json!({
                        "id": c.id,
                        "kind": kind,
                        "thread": thread,
                        "want": c.want,
                        "subject": crate::present::mailpush::plain_line(&c.subject),
                        "from": who(&c.from),
                        "head": crate::present::mailpush::plain_line(&head_fmt(&c.head)),
                        "n": c.n,
                        "unread": c.status == "unread",
                        "status": c.status,
                        "ago": ago(now, c.last)
                    })
                }).collect()
            };
            let rows = crate::statehost::policy_of(hub)
                .and_then(|p| p.with_state(|st| format_rows(&|th| st.threads.get(th).map(|t| t.title.clone()).filter(|t| !t.is_empty()))))
                .unwrap_or_else(|| format_rows(&|_| None));
            v["mail"] = Value::Array(rows); v["mailTotal"] = json!(page.total);
        }
        "tasks" => { drop(w); if let Some(d) = crate::term::driver::get(hub) { let t = d.tasks_view(bot).await; v["tasks"] = t["items"].clone(); v["taskRuns"] = t["runs"].clone(); } }
        _ => {}
    }
    (chat_th, Some(v))
}

/// The tabs read from a bots world alone (this hub's, or a linked machine's mirror): Memory, Routines, Space and Settings fill `v` and say true.
fn tab_of_world(w: &super::world::World, bot: &str, on: &str, now: u64, from: usize, v: &mut Value) -> bool {
    let Some(me) = w.bot(bot) else { return false };
    match on {
        "memory" => {
            let mut ms: Vec<_> = w.mems.values().filter(|m| m.bot == bot).collect(); ms.sort_by(|a, c| c.updated.cmp(&a.updated).then_with(|| a.key.cmp(&c.key)));
            let starts = memory_pages(ms.iter().map(|m| m.text.len() + m.key.len() + 96));
            let at = starts.iter().rposition(|s| *s <= from).unwrap_or(0); let first = starts.get(at).copied().unwrap_or(0);
            let end = starts.get(at + 1).copied().unwrap_or(ms.len());
            let rows: Vec<Value> = ms[first..end].iter().map(|m| json!({"key":m.key,"kind":m.kind,"text":m.text,"tags":m.tags,"updated":ago(now, m.updated)})).collect();
            v["memoryMore"] = json!(ms.len() - end); v["memoryFrom"] = json!(first); v["memoryTotal"] = json!(ms.len()); v["memory"] = Value::Array(rows);
            if end < ms.len() { v["memoryNext"] = json!(end) }
            if at > 0 { v["memoryPrev"] = json!(starts[at - 1]) }
        }
        "routines" => {
            let z = super::clock::Zones { settings: &w.settings };
            let mut rs: Vec<_> = w.routines.values().filter(|r| r.bot == bot && !r.deleted).collect(); rs.sort_by(|a, c| a.id.cmp(&c.id));
            v["routines"] = rs.iter().map(|r| { let s = super::sched_text::row(&z, r, now);
                json!({"id":r.id,"name":r.name,"cron":r.cron,"when":s.when,"prompt":r.prompt,"on":r.on,"last":ago(now, r.last),"ran":ran_text(now, r.last),"kind":s.kind,"label":s.when,"next":s.next_text,"rel":s.rel,"done":s.done}) }).collect();
        }
        "space" => {
            let spec = w.spaces.get(bot).map(String::as_str).unwrap_or("");
            v["space"] = serde_json::from_str::<Value>(spec).ok().filter(Value::is_object).unwrap_or(Value::Null);
            v["spacePage"] = json!(w.pages.get(bot).map_or(false, |p| !p.0.is_empty()));
        }
        "settings" => { v["persona"] = json!(me.persona); v["created"] = json!(ago(now, me.created)); if super::recall::enabled(w) { v["recall"] = json!({"on": super::recall::bot_on(w, bot)}) } }
        _ => return false,
    }
    true
}

/// A linked machine's bot, read-only from its mirror: its chat (its thread there, which takes messages through the link), space, memory, routines and
/// settings. `edit` is false and `mark` names the machine: changes are made there (a request about it is answered "that is done on its own machine").
pub fn far_page(w: &super::world::World, bot: &str, tab: &str, now: u64, from: usize, uber: bool, mark: &Value) -> Option<Value> {
    let me = w.bot(bot).filter(|b| !b.deleted)?;
    let on = if FAR_TABS.contains(&tab) { tab } else { "chat" };
    let mut v = json!({"kind":"bot","id":bot,"name":me.name,"title":me.name,"look":me.look,"color":me.color,"auto":me.auto,"tab":on,"navTab":on,"tabs":tabs_json(&FAR_TABS),"subtabs":[],"edit":false,"uber":uber,"chat":me.thread,"mark":mark});
    tab_of_world(w, bot, on, now, from, &mut v);
    Some(v)
}
/// What a bot of a linked machine shows here: what its mirror holds
const FAR_TABS: [&str; 5] = ["chat", "space", "memory", "routines", "settings"];

/// The uberbot a linked machine's mirror names, when it is a live bot there ("" for none)
pub fn mirrored_uber(w: &super::world::World) -> String { let b = w.setting("uber.bot", ""); if crate::net::far::is(&b) && w.live(&b) { b } else { String::new() } }
/// Which uberbot this hub's clients show: this hub's own; with none, the first linked machine's (in the order the machines are shown) that has one
pub fn uber_shown(here: &str, far: &[String]) -> String { if !here.is_empty() { return here.to_string() } far.iter().find(|b| !b.is_empty()).cloned().unwrap_or_default() }
/// Each shown linked machine's bots world: `f(link, its marker, world)`, in the machines' order
fn each_far(hub: &Arc<Hub>, mut f: impl FnMut(&str, &Value, &super::world::World)) {
    let Some(fv) = hub.far() else { return };
    let m = hub.mirrors();
    for (link, name) in m.names() { let mark = m.mark(&name); fv.bots(&link, &mut |w| f(&link, &mark, w)); }
}
/// One shown linked machine's bots world (nothing when it is not shown: sync off, or not the owner's)
fn on_far(hub: &Arc<Hub>, link: &str, mut f: impl FnMut(&Value, &super::world::World)) { each_far(hub, |l, mark, w| if l == link { f(mark, w) }) }
/// The far uberbot shown here ("" when this hub has one of its own, or no linked machine does)
async fn far_uber(hub: &Arc<Hub>) -> String {
    let here = match of(hub) { Some(b) => b.world_read().await.uber_bot(), None => String::new() };
    if !here.is_empty() { return String::new() }
    let mut far = vec![]; each_far(hub, |_, _, w| far.push(mirrored_uber(w)));
    uber_shown("", &far)
}

/// The one uberbot as this hub shows it, `(id, name)`: its own, else the one a linked machine holds (the home is there), read from that
/// machine's mirror; empty when there is none anywhere. One bot whichever machine is asked (net/presence.rs).
pub async fn uber_named(hub: &Arc<Hub>) -> (String, String) {
    if let Some(b) = of(hub) { let w = b.world_read().await; let u = w.uber_bot(); if !u.is_empty() { let n = w.bot(&u).map(|x| x.name.clone()).unwrap_or_default(); return (u, n) } }
    far_uber_named(hub)
}
fn far_uber_named(hub: &Arc<Hub>) -> (String, String) {
    let mut far = vec![]; each_far(hub, |_, _, w| far.push(mirrored_uber(w)));
    let u = uber_shown("", &far);
    if u.is_empty() { return Default::default() }
    let mut name = String::new(); each_far(hub, |_, _, w| if name.is_empty() { if let Some(b) = w.bot(&u) { name = b.name.clone() } });
    (u, name)
}

/// All post-assemble bots metadata needed by `view.open` / `view.update`, gathered in a single `bots.world_read()` acquisition
/// and cached across steady-state view updates until `bots.world` or `mirrors` advances.
#[derive(Clone)]
pub struct ViewBotsMeta {
    pub has_local_uber: bool,
    pub uber_named: (String, String),
    pub conflicts: Vec<crate::present::fleet::mem_conflict::MemoryConflictCard>,
}
#[derive(Clone)]
pub(crate) struct ViewMetaCached {
    world_seen: usize,
    bots_meta_rev: u64,
    far_bots_gen: u64,
    conflict_uid: String,
    here_name: String,
    meta: ViewBotsMeta,
}
pub async fn view_meta(hub: &Arc<Hub>, conflict_uid: &str, here_name: &str) -> ViewBotsMeta {
    if let Some(b) = of(hub) {
        let far_bots_gen = hub.mirrors().far_bots_generation();
        let bots_meta_rev = crate::statehost::policy_of(hub).map_or(0, |p| p.bots_meta_rev());
        let store_len = hub.store.len();
        let seen_now = b.world_seen_now();
        let cache_valid = |c: &ViewMetaCached| {
            (c.meta.has_local_uber || c.far_bots_gen == far_bots_gen)
                && c.conflict_uid == conflict_uid
                && (c.meta.conflicts.is_empty() || c.here_name == here_name)
                && if bots_meta_rev != 0 {
                    c.bots_meta_rev == bots_meta_rev
                } else {
                    store_len <= seen_now && c.world_seen == seen_now
                }
        };
        if let Some(hit) = b.view_meta_cache.lock().unwrap().as_ref().filter(|c| cache_valid(c)) {
            return hit.meta.clone();
        }
        let (seen, has_local_uber, local_named, conflicts) = {
            let w = b.world_read().await;
            let u = w.uber_bot();
            let has_local = !u.is_empty();
            let named = if has_local {
                let n = w.bot(&u).map(|x| x.name.clone()).unwrap_or_default();
                Some((u, n))
            } else {
                None
            };
            let prefix = format!("uber.r.{conflict_uid}.memx:");
            let conflicts = if w.ub.settings_prefix(&prefix).next().is_some() {
                crate::present::fleet::mem_conflict::conflict_cards_from_state(hub, &w.ub, conflict_uid, here_name)
            } else {
                Vec::new()
            };
            (w.lines_seen(), has_local, named, conflicts)
        };
        let uber_named = local_named.unwrap_or_else(|| far_uber_named(hub));
        let meta = ViewBotsMeta { has_local_uber, uber_named, conflicts };
        *b.view_meta_cache.lock().unwrap() = Some(ViewMetaCached {
            world_seen: seen,
            bots_meta_rev,
            far_bots_gen,
            conflict_uid: conflict_uid.to_string(),
            here_name: here_name.to_string(),
            meta: meta.clone(),
        });
        return meta;
    }
    let uber_named = far_uber_named(hub);
    let conflicts = crate::present::fleet::mem_conflict::conflict_cards_now(hub, conflict_uid).await;
    ViewBotsMeta { has_local_uber: false, uber_named, conflicts }
}

/// Delete bot's confirm, the same on every client (each shows it as it is, translated): the bot by name and exactly what `bots.delete`
/// removes with it (rpc.rs `delete`: its threads, its routines, its home folder)
pub fn delete_ask(name: &str) -> Value { json!({"title":format!("Delete {name}?"),"body":format!("This removes {name}'s threads, its routines and its home folder."),"yes":"Delete bot"}) }

/// The phone data API (data/1 `bots.list`): this machine's live bots and rooms. A bot's conversation is its own thread (open it like any thread).
pub async fn directory(hub: &Arc<Hub>) -> serde_json::Value {
    let (mut bots, mut rooms, mut here_rooms, mut uber) = (vec![], vec![], std::collections::HashSet::new(), String::new());
    if let Some(b) = of(hub) { let w = b.world_read().await; uber = w.uber_bot(); let (bs, rs) = rows_of(&w, &uber, &Value::Null); bots = bs; rooms = rs; here_rooms = w.rooms.values().filter(|r| !r.deleted).map(|r| r.id.clone()).collect(); }
    let mut far = vec![]; each_far(hub, |_, _, w| far.push(mirrored_uber(w)));
    let uber = uber_shown(&uber, &far);
    each_far(hub, |_, mark, w| { let (bs, rs) = rows_of(w, &uber, mark); bots.extend(bs); rooms.extend(far_rooms(rs, &here_rooms)); });
    // a home move: the uberbot's row says where it is going (net/homemove.rs `moving_note`), as the desktop's sidebar does
    if let Some(("work", _)) = crate::net::homemove::moving_note(&hub.setting("home.moving").await.unwrap_or_default(), crate::hub::now_ms() / 1000) { if let Some(b) = bots.iter_mut().find(|b| b["uber"] == true && b["mark"].is_null()) { b["note"] = serde_json::json!("working") } }
    // (and asleep, or away on a cloud machine, while its home does not answer: the desktop row's words, present/screen.rs)
    if let Some(b) = bots.iter_mut().find(|b| b["uber"] == true && b["mark"]["away"] == true) {
        let (mood, note) = crate::present::screen::away_word(crate::present::screen::home_is_cloud(&hub.setting("home.at").await.unwrap_or_default(), &hub.setting(crate::net::alwayson::SETTING).await.unwrap_or_default()));
        b["mood"] = serde_json::json!(mood); b["note"] = serde_json::json!(note);
    }
    room_projects(hub, &mut rooms);
    bot_work(hub, &mut bots);
    serde_json::json!({"bots":bots,"rooms":rooms})
}
/// Each bot's `work`: its own threads as rows under it, the same the desktop's sidebar lists (present/botwork.rs); null for a bot with none.
fn bot_work(hub: &Arc<Hub>, bots: &mut [Value]) {
    let Some(pol) = crate::statehost::policy_for(hub) else { return };
    let now = crate::hub::now_ms() / 1000;
    hub.mirrors().shown(|far| pol.with_state(|st| for b in bots.iter_mut() {
        let (id, name, mark) = (b["id"].as_str().unwrap_or("").to_string(), b["name"].as_str().unwrap_or("").to_string(), b["mark"].clone());
        let of = if crate::net::far::is(&id) { far.iter().map(|(_, f)| *f).find(|f| f.bots_nav.contains_key(&id)) } else { Some(st) };
        b["work"] = of.map_or(Value::Null, |s| crate::present::botwork::listed(st, s, now, &id, &name, &mark));
    }));
}
/// Each room's `project`: the one project it belongs to (`State::room_project`), whose sidebar row lists it, "" for a room of no one project.
/// This hub's state says it of this hub's rooms, a linked machine's mirror of that machine's (the presenter's Crew list reads the same: present/screen.rs `room_rows`).
fn room_projects(hub: &Arc<Hub>, rooms: &mut [Value]) {
    if rooms.is_empty() { return }
    let Some(pol) = crate::statehost::policy_for(hub) else { return };
    hub.mirrors().shown(|far| pol.with_state(|st| for r in rooms.iter_mut() {
        let id = r["id"].as_str().unwrap_or("");
        let of = |s: &crate::state::State| s.rooms_nav.get(id).map(|n| s.room_project(n).unwrap_or("").to_string());
        let p = of(st).or_else(|| far.iter().find_map(|(_, f)| of(f))).unwrap_or_default();
        r["project"] = json!(p);
    }));
}
/// A linked machine's rooms as listed here: a room shared across machines is kept on each under the same id, and this machine's copy is the one listed
pub fn far_rooms(rows: Vec<Value>, here: &std::collections::HashSet<String>) -> Vec<Value> { rows.into_iter().filter(|r| !here.contains(&crate::net::far::local(r["id"].as_str().unwrap_or("")))).collect() }
/// A bots world's live bots and rooms (oldest first) as `bots.list` rows; `uber` is the bot shown as the uberbot, `mark` the machine's marker (null for this one);
/// `delete` says the row offers Delete bot (`bot.delete`): this machine's bots but the uberbot, `ask` its confirm (`delete_ask`); on a room, Delete room (`room.delete`): this machine's rooms
pub fn rows_of(w: &super::world::World, uber: &str, mark: &Value) -> (Vec<Value>, Vec<Value>) {
    let mut bots: Vec<_> = w.bots.values().filter(|x| !x.deleted).map(|x| (x.created, x.id.clone(), json!({"id":x.id,"name":x.name,"thread":x.thread,"look":x.look,"color":x.color,"uber":!uber.is_empty() && x.id == uber,"mark":mark,"delete":mark.is_null() && x.id != uber}))).collect();
    // who does its long work (bots/own.rs), for a client that can change it (`bot.mode`): this machine's bots
    if mark.is_null() { for b in bots.iter_mut() { let c = super::own::coordinates(&w.setting(&super::own::mode_key(&b.1), ""), b.2["uber"] == true); b.2["mode"] = json!(if c { "coordinator" } else { "worker" }); } }
    for b in bots.iter_mut().filter(|b| b.2["delete"] == true) { let n = b.2["name"].as_str().unwrap_or("").to_string(); b.2["ask"] = delete_ask(&n); }
    bots.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut rooms: Vec<_> = w.rooms.values().filter(|x| x.listed() && !x.swarm() && !crate::net::far::local(&x.id).starts_with("dm:")).map(|x| (x.created, x.id.clone(), json!({"id":x.id,"name":x.name,"members":x.members,"mark":mark,"delete":mark.is_null()}))).collect();
    rooms.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    (bots.into_iter().map(|x| x.2).collect(), rooms.into_iter().map(|x| x.2).collect())
}
/// A post as a room's page shows it, with its Markdown blocks and code to copy (md/copy.rs: `copy`, [{text, cmd}]) when it has any.
/// `names` notes what its links were called, for a caller that keeps the result.
fn post_json(p: &Value, from: &str, now: u64, names: &mut crate::present::reflabel::Seen) -> Value {
    let txt = p["text"].as_str().unwrap_or("");
    let mut blocks = crate::present::thread::md_blocks(txt);
    crate::md::links::filter_file_links(&mut blocks, &|_| false);
    crate::present::reflabel::apply_now(&mut blocks, p["thread"].as_str().unwrap_or(""), txt, names);
    let mut o = json!({"id":p["id"],"from":from,"text":p["text"],"ago":ago(now, p["at"].as_u64().unwrap_or(0)),"mine":from == "you","blocks":blocks});
    if let Some(images) = p["images"].as_array() {
        let paths: Vec<_> = images.iter().filter_map(Value::as_str).map(str::to_owned).collect();
        o["images"] = json!(crate::present::thread::images_for_paths(p["id"].as_str().unwrap_or(""), &paths));
    }
    let c = crate::md::copy::spans(txt); if !c.is_empty() { o["copy"] = json!(c) }
    crate::present::reflabel::with_links(&mut o, p["thread"].as_str().unwrap_or(""), names);
    o
}
/// MBots.room.view for a room here (MBots.room.view.loc): `{kind:"room", id, name, title, members, posts:[{id, from, text, ago, mine}], ephemeral, closed, keep}`
/// (`keep`: the page offers Keep this room, `bots.room_keep`), the newest 200 posts oldest first. None for an unknown room.
pub async fn room_page(hub: &Arc<Hub>, room: &str, now: u64) -> Option<Value> {
    let (mut pg, deferred) = room_page_deferred(hub, room, now).await?;
    if let Some(rp) = deferred {
        if rp.is_swarm {
            if let Some(sw) = pg.get_mut("swarm").and_then(Value::as_object_mut) {
                sw.insert("posts".into(), rp.posts.as_ref().clone());
            }
        } else if let Some(o) = pg.as_object_mut() {
            o.insert("posts".into(), rp.posts.as_ref().clone());
        }
    }
    Some(pg)
}

/// Like `room_page`, but returns local room/swarm `posts` as a shared `DeferredRoomPosts` sidecar
/// (leaving `posts: []` in the returned shell) so `present/screen.rs` and `view.delta` avoid cloning
/// and deep-diffing up to 200 rendered Markdown post trees on steady-state ticks.
pub async fn room_page_deferred(hub: &Arc<Hub>, room: &str, now: u64) -> Option<(Value, Option<DeferredRoomPosts>)> {
    if room.starts_with("dm:") { return None }
    if room.contains('~') { // a linked machine's room, from its mirror; a post goes there (net/rpc.rs holds it while that machine is away)
        let mut head = None; on_far(hub, &crate::net::far::link(room), |mark, w| head = w.room(room).map(|r| (r.name.clone(), r.members.iter().map(|m| w.bot(m).map_or(m.clone(), |b| b.name.clone())).collect::<Vec<_>>(), mark.clone(), (r.ephemeral, r.closed))));
        let (name, members, mark, life) = head?;
        let posts: Vec<Value> = room_posts(hub, room, 200).await?.into_iter().map(|p| { let from = p["from"].as_str().unwrap_or("").to_string();
            post_json(&p, &from, now, &mut Default::default()) }).collect();
        return Some((json!({"kind":"room","id":room,"name":name,"title":name,"members":members.join(", "),"posts":posts,"mark":mark,"ephemeral":life.0,"closed":life.1,"keep":false}), None))
    }
    let b = of(hub)?;
    let (name, members, life, swarm, lines, board_snap) = {
        let w = b.world_read().await;
        let r = w.room(room).filter(|r| !r.deleted)?;
        let sw = r.swarm();
        let lines = if sw { vec![] } else { w.room_lines.get(room).cloned().unwrap_or_default() };
        let snap = if sw { super::rpc::Bots::board_snap(&w, room) } else { None };
        (r.name.clone(), super::swarm::names(&w, r).into_iter().map(|x| x.1).collect::<Vec<_>>(), (r.ephemeral, r.closed), sw, lines, snap)
    };
    let mut deferred: Option<DeferredRoomPosts> = None;
    if !swarm {
        let key = NonSwarmPostsKey {
            store_id: hub.store.instance_id(),
            room: room.to_string(),
            limit: 200,
            lines_len: lines.len(),
            tail_hash: tail_lines_hash(&lines, 200),
            home_dir: hub.cfg.home.clone(),
        };
        // looked up without the cache's lock (the names are read under the state's)
        let names = NON_SWARM_ROOM_POSTS_CACHE.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|e| e.key == key).map(|e| Arc::clone(&e.names));
        if let Some(names) = names.filter(|n| !n.current()) {
            NON_SWARM_ROOM_POSTS_CACHE.lock().unwrap_or_else(|e| e.into_inner()).retain(|e| e.key != key || !Arc::ptr_eq(&e.names, &names));
        }
        let hit = {
            let mut g = NON_SWARM_ROOM_POSTS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(pos) = g.iter().position(|e| e.key == key) {
                let mut entry = g.remove(pos);
                refresh_posts_ago(&mut entry.posts, &entry.ats, &mut entry.id, &mut entry.eval_now, &mut entry.valid_until, now);
                let out = DeferredRoomPosts { id: entry.id, is_swarm: false, posts: Arc::clone(&entry.posts) };
                g.push(entry);
                Some(out)
            } else {
                None
            }
        };
        deferred = match hit {
            Some(rp) => Some(rp),
            None => {
                let hub2 = hub.clone();
                // A failed worker defaults to an incomplete page too.
                let (rendered, ats, names, complete) = tokio::task::spawn_blocking(move || {
                    let raw = super::swarm::read_room_events_from_store(&hub2.store, &lines, 200, "");
                    let complete = super::swarm::complete_tail(&lines, 200, &raw);
                    let mut out = Vec::with_capacity(raw.len());
                    let mut ats = Vec::with_capacity(raw.len());
                    let mut names = crate::present::reflabel::Seen::default();
                    for (_, e) in raw {
                        let p = room_post(&hub2, &e);
                        let from = p["from"].as_str().unwrap_or("").to_string();
                        ats.push(p["at"].as_u64().unwrap_or(0));
                        out.push(post_json(&p, &from, now, &mut names));
                    }
                    (out, ats, names, complete)
                }).await.unwrap_or_default();
                let valid_until = ats.iter().fold(u64::MAX, |acc, &at| acc.min(ago_next_change(now, at)));
                let posts_arc = Arc::new(Value::Array(rendered));
                let id = next_room_posts_id();
                if complete {
                    let mut g = NON_SWARM_ROOM_POSTS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
                    g.retain(|e| e.key != key);
                    if g.len() >= ROOM_PAGE_POSTS_CACHE_CAP { g.remove(0); }
                    g.push(NonSwarmPostsCached {
                        key,
                        id,
                        posts: Arc::clone(&posts_arc),
                        ats,
                        eval_now: now,
                        valid_until,
                        names: Arc::new(names),
                    });
                }
                Some(DeferredRoomPosts { id, is_swarm: false, posts: posts_arc })
            }
        };
    }
    // Life.keep: a bots' exchange opened by its id offers Keep (a linked machine's is kept there)
    let mut pg = json!({"kind":"room","id":room,"name":name,"title":name,"members":members.join(", "),"posts":[],"ephemeral":life.0,"closed":life.1,"keep":life.0});
    // a swarm's room (docs/SWARM.md): its board as the swarm page draws it (members with live state and colour, posts with tags, claims) and the controls it offers
    if swarm {
        if let Some(snap) = board_snap {
            let (mut sw, sw_posts) = b.board_from_mode_deferred(room, snap, "", 200, super::swarm::BoardMode::RoomPage { now }).await;
            let st = sw["room"]["state"].as_str().unwrap_or("").to_string();
            let acts: Vec<Value> = match st.as_str() { "active" => vec![json!({"label":"Pause","action":"swarm-act","value":"pause"}), json!({"label":"Stop","action":"swarm-act","value":"stop"})],
                "paused" => vec![json!({"label":"Resume","action":"swarm-act","value":"resume"}), json!({"label":"Stop","action":"swarm-act","value":"stop"})], _ => vec![] };
            sw["actions"] = json!(acts); sw["ended"] = json!(st == "done" || st == "stopped");
            pg["swarm"] = sw;
            deferred = sw_posts;
        }
    }
    Some((pg, deferred))
}
/// a room's life (ephemeral, closed), here or in a linked machine's mirror; None for an unknown room
/// Whether `room.delete` may delete it: a room of this machine the lists show (no bots' exchange, swarm or direct line)
pub async fn room_deletable(hub: &Arc<Hub>, room: &str) -> bool {
    if room.is_empty() || room.contains('~') || room.starts_with("dm:") { return false }
    let Some(b) = of(hub) else { return false }; let w = b.world_read().await; w.room(room).map_or(false, |r| r.listed() && !r.swarm())
}
/// What a room link opens (`link.resolve`): any room that is not deleted (a listed room, a bots' exchange, a swarm), here or in a linked machine's mirror,
/// as `(swarm, name)`. Not the directory: that one lists neither swarms nor exchanges, and a link to a swarm Bub wrote opened nothing (Dec 2026).
pub async fn room_link(hub: &Arc<Hub>, room: &str) -> Option<(bool, String)> {
    if room.is_empty() || crate::net::far::local(room).starts_with("dm:") { return None }
    if room.contains('~') { let mut got = None; on_far(hub, &crate::net::far::link(room), |_, w| got = w.room(room).filter(|r| !r.deleted).map(|r| (r.swarm(), r.name.clone()))); return got }
    let b = of(hub)?; let w = b.world_read().await; w.room(room).filter(|r| !r.deleted).map(|r| (r.swarm(), r.name.clone()))
}
pub async fn room_life(hub: &Arc<Hub>, room: &str) -> Option<(bool, bool)> {
    if room.contains('~') { let mut life = None; on_far(hub, &crate::net::far::link(room), |_, w| life = w.room(room).map(|r| (r.ephemeral, r.closed))); return life }
    let b = of(hub)?; let w = b.world_read().await; w.room(room).map(|r| (r.ephemeral, r.closed))
}
/// Locate a mirrored room by its local, room-scoped image path. The owner
/// checks the matching post before returning any bytes.
pub async fn mirrored_snapshot(hub: &Arc<Hub>, entry: &str, path: &str) -> Option<crate::files::mimg::Snap> {
    use crate::{files::room_images, net::far};
    let id = std::path::Path::new(path).file_name()?.to_str()?;
    let link = far::link(entry);
    let mut room = None;
    on_far(hub, &link, |_, w| {
        room = w.rooms.values().find(|r| !r.deleted && !far::local(&r.id).starts_with("dm:")
            && room_images::file(&hub.cfg.home, &r.id, id).is_ok_and(|p| p == std::path::Path::new(path)))
            .map(|r| r.id.clone());
    });
    of(hub)?.fetch_room_image(&room?, entry, id).await
}
fn room_post(hub: &Hub, e: &Value) -> Value {
    let mut post = json!({"id":e["id"],"from":e["from"],"text":e["text"],"at":e["at"]});
    if e["attachments"].is_array() {
        post["attachments"] = e["attachments"].clone();
        post["images"] = json!(crate::files::room_images::paths(&hub.cfg.home, e["room"].as_str().unwrap_or(""), &e["attachments"]));
    }
    post
}
async fn room_posts_from_lines_async(hub: &Arc<Hub>, lines: Vec<usize>, limit: usize) -> Vec<serde_json::Value> {
    if lines.is_empty() || limit == 0 { return vec![] }
    let hub2 = hub.clone();
    tokio::task::spawn_blocking(move || {
        super::swarm::read_room_events_from_store(&hub2.store, &lines, limit, "")
            .into_iter()
            .map(|(_, e)| room_post(&hub2, &e))
            .collect()
    }).await.unwrap_or_default()
}
/// Result of looking up a room's posts: distinguishes confirmed deletion (`RoomDeleted`)
/// from temporary unavailability (bots/mirror not ready yet, or never-seen room).
#[derive(Debug)]
pub enum RoomPostsStatus {
    Found(Vec<serde_json::Value>),
    Deleted,
    Missing,
}

/// `room.posts` lookup distinguishing live rooms, confirmed `RoomDeleted` rooms, and unavailable/missing rooms.
pub async fn room_posts_status(hub: &Arc<Hub>, room: &str, limit: usize) -> RoomPostsStatus {
    if room.contains('~') {
        let link = crate::net::far::link(room);
        let mut state: Option<Result<Vec<usize>, bool>> = None;
        on_far(hub, &link, |_, w| {
            if w.room(room).is_some() {
                state = Some(Ok(w.room_lines.get(room).cloned().unwrap_or_default()));
            } else {
                state = Some(Err(w.rooms.get(room).is_some_and(|r| r.deleted)));
            }
        });
        return match state {
            Some(Ok(lines)) => {
                let Some(fv) = hub.far() else { return RoomPostsStatus::Missing };
                let posts = lines.iter().rev().take(limit).rev()
                    .filter_map(|n| fv.event(&link, *n))
                    .filter_map(|raw| serde_json::from_str::<Value>(&raw).ok())
                    .map(|e| room_post(hub, &e))
                    .collect();
                RoomPostsStatus::Found(posts)
            }
            Some(Err(true)) => RoomPostsStatus::Deleted,
            _ => RoomPostsStatus::Missing,
        };
    }
    let Some(b) = of(hub) else { return RoomPostsStatus::Missing };
    let w = b.world_read().await;
    if w.room(room).is_none() {
        return if w.rooms.get(room).is_some_and(|r| r.deleted) {
            RoomPostsStatus::Deleted
        } else {
            RoomPostsStatus::Missing
        };
    }
    let lines = w.room_lines.get(room).cloned().unwrap_or_default();
    drop(w);
    RoomPostsStatus::Found(room_posts_from_lines_async(hub, lines, limit).await)
}

/// `room.posts`: the newest `limit` posts of a room, oldest first (`{id, from, text, at}`).
pub async fn room_posts(hub: &Arc<Hub>, room: &str, limit: usize) -> Option<Vec<serde_json::Value>> {
    match room_posts_status(hub, room, limit).await {
        RoomPostsStatus::Found(posts) => Some(posts),
        RoomPostsStatus::Deleted | RoomPostsStatus::Missing => None,
    }
}

#[cfg(test)]
mod far_tests {
    use super::*;
    use super::super::world::World;
    fn world(lines: &[Value]) -> World { let mut w = World::default(); for (i, l) in lines.iter().enumerate() { w.apply_numbered(i + 1, &l.to_string()) } w }
    fn boat() -> World { world(&[json!({"$":"BotSet","id":"L~bub","name":"Bub","thread":"L~tb","look":7,"persona":"kind","at":1}),
        json!({"$":"BotSet","id":"L~cal","name":"Calendar","thread":"L~tc","look":3,"persona":"","at":2}), json!({"$":"UberSet","bot":"L~bub","uid":"u","at":3}),
        json!({"$":"MemorySaved","bot":"L~bub","key":"tea","kind":"fact","text":"likes green tea","tags":"","at":4}),
        json!({"$":"RoutineSet","id":"L~o1","bot":"L~bub","name":"Morning","cron":"daily 09:00","prompt":"plan the day","on":true,"at":5}),
        json!({"$":"SpaceSet","bot":"L~bub","spec":"{\"title\":\"Desk\",\"blocks\":[]}","at":6}),
        json!({"$":"RoomSet","id":"L~r9","name":"Ring","members":"L~bub","at":7}), json!({"$":"RoomSet","id":"L~r2","name":"Shared","members":"L~bub","at":7}),
        json!({"$":"RoomPosted","id":"L~p1","room":"L~r9","from":"you","text":"ding","hop":0,"at":8}), json!({"$":"RoomSet","id":"L~dm:a:b","name":"x","members":"","at":8})]) }
    #[test] fn a_linked_machines_bot_page_is_read_only_from_its_mirror() {
        let (w, mark) = (boat(), crate::mirror::mark_of("boat-hub", false));
        let p = far_page(&w, "L~bub", "memory", 100, 0, true, &mark).unwrap();
        assert_eq!((p["edit"].as_bool(), p["uber"].as_bool(), p["chat"].as_str(), p["mark"]["short"].as_str()), (Some(false), Some(true), Some("L~tb"), Some("boat-hub")));
        assert_eq!(p["memory"][0]["text"], "likes green tea");
        assert_eq!(p["tabs"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap()).collect::<Vec<_>>(), ["chat", "space", "memory", "routines", "settings"]);
        let r = far_page(&w, "L~bub", "routines", 100, 0, true, &mark).unwrap(); assert_eq!(r["routines"][0]["name"], "Morning");
        let sp = far_page(&w, "L~bub", "space", 100, 0, true, &mark).unwrap(); assert_eq!(sp["space"]["title"], "Desk");
        let st = far_page(&w, "L~bub", "settings", 100, 0, true, &mark).unwrap(); assert_eq!(st["persona"], "kind");
        assert_eq!(far_page(&w, "L~bub", "hooks", 100, 0, true, &mark).unwrap()["tab"], "chat", "a tab the mirror does not hold opens Chat");
        assert!(far_page(&w, "L~nobody", "chat", 100, 0, false, &mark).is_none());
        assert_eq!(w.room_lines["L~r9"], vec![9], "a post is found again by its place in the mirror");
    }

    #[test]
    fn mail_list_page_carries_want_off_lock_equivalently() {
        let w = world(&[
            json!({"$":"BotSet","id":"b1","name":"Alex","thread":"tb1","look":1,"persona":"helper","at":1}),
            json!({"$":"BotSet","id":"b2","name":"Sam","thread":"tb2","look":2,"persona":"","at":2}),
            json!({"$":"MailPosted","id":"m1","conv":"c1","from":"bot:b2","to":"bot:b1","kind":"mail","want":"reply","head":"Check backplane://thread/tb2","size":20,"at":100}),
            json!({"$":"MailPosted","id":"m2","conv":"c2","from":"person","to":"bot:b1","kind":"mail","want":"fyi","head":"Status update","size":13,"at":200}),
        ]);
        let page = super::super::mail::requests::list_page(&w, &json!({"bot":"b1","n":40}));
        let full = super::super::mail::requests::list(&w, &json!({"bot":"b1","n":40}));
        assert_eq!(page.total, full["total"].as_u64().unwrap() as usize);
        assert_eq!(page.rows.len(), 2);
        assert_eq!(page.rows[0].id, "c2");
        assert_eq!(page.rows[0].want, "fyi");
        assert_eq!(page.rows[1].id, "c1");
        assert_eq!(page.rows[1].want, "reply");
        // Verify off-lock DiskMap clone reads recall settings identically to world methods
        let settings = w.settings.clone();
        assert_eq!(settings.get("recall.bots").as_deref() == Some("on"), super::super::recall::enabled(&w));
    }

    #[test]
    fn ago_next_change_exact_parity_across_all_buckets() {
        assert_eq!(super::ago_next_change(1000, 0), u64::MAX);
        let at = 1_700_000_000u64;
        let test_offsets: Vec<u64> = (0..125)
            .chain(3595..3665)
            .chain(86395..86465)
            .chain(172795..172810)
            .collect();
        for off in test_offsets {
            let now = at + off;
            let cur = super::ago(now, at);
            let next = super::ago_next_change(now, at);
            assert!(next > now, "next={next} must be > now={now}");
            assert_eq!(super::ago(next - 1, at), cur, "ago must not change before next={next} (at={at}, now={now})");
            assert_ne!(super::ago(next, at), cur, "ago must change at next={next} (at={at}, now={now})");
        }
        // now < at stays "just now" until at + 60
        assert_eq!(super::ago_next_change(at - 10, at), at + 60);
        assert_eq!(super::ago(at + 59, at), super::ago(at - 10, at));
        assert_ne!(super::ago(at + 60, at), super::ago(at - 10, at));
    }

    #[test]
    fn deferred_room_posts_delta_parity_and_bench_200_posts() {
        use crate::delta::{self, SnapDiffCtx};
        let base_at = 1_750_000_000u64;
        let now = base_at + 45;
        let ats: Vec<u64> = (0..200u64).map(|i| base_at.saturating_sub((199 - i) * 30)).collect();
        let make_posts = |t: u64| -> Value {
            Value::Array(ats.iter().enumerate().map(|(i, &at)| json!({
                "id": format!("p{i:03}"),
                "from": if i % 3 == 0 { "you" } else { "worker-1" },
                "text": format!("Post #{i} with **markdown** and `code_snippet_{i}()`"),
                "ago": super::ago(t, at),
                "mine": i % 3 == 0,
                "blocks": [
                    {"tag": "p", "kids": [{"text": format!("Post #{i} body paragraph with details.")}]},
                    {"tag": "pre", "kids": [{"text": format!("fn work_{i}() {{ println!(\"ok\"); }}")}]},
                ],
                "copy": [{"text": format!("fn work_{i}()"), "cmd": false}],
            })).collect())
        };

        let mut posts_arc = Arc::new(make_posts(now));
        let mut posts_id = super::next_room_posts_id();
        let mut eval_now = now;
        let mut valid_until = ats.iter().fold(u64::MAX, |acc, &at| acc.min(super::ago_next_change(now, at)));

        let make_shell = |state: &str| -> Value {
            json!({
                "shown": {
                    "bot": {
                        "kind": "room",
                        "id": "sw1",
                        "name": "Perf Swarm",
                        "posts": [],
                        "swarm": {
                            "room": {"id": "sw1", "state": state},
                            "members": [{"member": "thread:t1", "state": state}],
                            "posts": [],
                            "claims": [],
                        }
                    }
                }
            })
        };
        let make_full = |state: &str, posts: &Value| -> Value {
            let mut v = make_shell(state);
            v["shown"]["bot"]["swarm"]["posts"] = posts.clone();
            v
        };

        // 1. Steady-state tick (now < valid_until): refresh_posts_ago keeps id unchanged,
        // and delta::diff_with_snaps matches uncached delta::diff 100% identically!
        let rp1 = super::DeferredRoomPosts { id: posts_id, is_swarm: true, posts: Arc::clone(&posts_arc) };
        super::refresh_posts_ago(&mut posts_arc, &ats, &mut posts_id, &mut eval_now, &mut valid_until, now + 5);
        assert_eq!(posts_id, rp1.id, "within valid_until must keep posts_id identical");
        let rp2 = super::DeferredRoomPosts { id: posts_id, is_swarm: true, posts: Arc::clone(&posts_arc) };

        let old_shell = make_shell("working");
        let new_shell = make_shell("idle");
        let old_full = make_full("working", &rp1.posts);
        let new_full = make_full("idle", &rp2.posts);

        let ctx = SnapDiffCtx { old_room_posts: Some(&rp1), new_room_posts: Some(&rp2), ..Default::default() };
        let fast_ops = delta::diff_with_snaps(&old_shell, &new_shell, &ctx).unwrap();
        let oracle_ops = delta::diff(&old_full, &new_full).unwrap();
        assert_eq!(fast_ops, oracle_ops, "steady-state deferred room posts delta must match oracle");

        // 2. Cross `ago` boundary: only changed posts update, delta matches oracle 100%.
        let now_next = valid_until;
        super::refresh_posts_ago(&mut posts_arc, &ats, &mut posts_id, &mut eval_now, &mut valid_until, now_next);
        assert_ne!(posts_id, rp1.id, "crossing valid_until must bump posts_id");
        assert_eq!(*posts_arc, make_posts(now_next), "refreshed posts must match freshly rendered oracle");
        let rp3 = super::DeferredRoomPosts { id: posts_id, is_swarm: true, posts: Arc::clone(&posts_arc) };
        let new_full_ago = make_full("idle", &rp3.posts);
        let ctx_ago = SnapDiffCtx { old_room_posts: Some(&rp2), new_room_posts: Some(&rp3), ..Default::default() };
        let fast_ops_ago = delta::diff_with_snaps(&new_shell, &new_shell, &ctx_ago).unwrap();
        let oracle_ops_ago = delta::diff(&new_full, &new_full_ago).unwrap();
        assert_eq!(fast_ops_ago, oracle_ops_ago, "ago-boundary delta must match oracle");

        // 3. Microbenchmark: 200-post steady-state view.delta (uncached oracle vs DeferredRoomPosts).
        let iters = 200usize;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(delta::diff(&old_full, &new_full));
        }
        let oracle_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;
        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(delta::diff_with_snaps(&old_shell, &new_shell, &ctx));
        }
        let fast_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;
        eprintln!(
            "BENCH Target #1 view.delta (200-post swarm room, {iters} iters): uncached={oracle_us:.1}us deferred={fast_us:.1}us speedup={:.1}x",
            oracle_us / fast_us.max(0.01)
        );
    }
}

