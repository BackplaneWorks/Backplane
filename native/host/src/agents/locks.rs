//! Named locks (docs/locks.md): one holder and a FIFO queue per name, `lock_acquire` / `lock_release` / `lock_cancel` / `lock_list`, `work_run`'s `lock`, the clients' `lock.release` / `lock.cancel`.
//! The record is the log's `LockChanged` (`lock.<name>`, `locks.names`), written whole after each transition. Every transition runs under `work_lock`, as the watch rows do: a read of the record and its
//! write cannot interleave, so one holder is structural. Nothing here blocks an MCP call: a queued thread ends its turn and a message wakes it; a queued job's row waits and is launched on its grant.
//! A reservation also owns the OS flock of `<lock dir>/bp-<name>.lock`, so a raw `flock` is excluded and an existing one holds the grant back (position 0). A job inherits that flock: it outlives the hub with the job.
//! `locks_tick` (every 15 s, and at start) drops parties that are gone, walks the leases and retries a grant. A copy of a log does none of it: the tools are refused, nothing is taken, nothing is re-armed.
pub use super::lockrec::*;
use super::{bg, lines::s, mcp::fail, now_s, work, Agents};
use serde_json::{json, Value};
use crate::plat::fs::OpenOptionsExt;
use std::{path::PathBuf, sync::Arc, time::Duration};

pub const COPY_LINE: &str = "named locks are off on a copy of a log (BACKPLANE_COPY=1): nothing is taken, released or queued here";
pub const BAD_NAME: &str = "lock name must contain 1..64 letters, digits, hyphens or underscores";
/// BAD_NAME and, when the name has something to keep, the name that would do: agents pass branches, files and addresses.
pub fn bad_name(name: &str) -> String {
    let slug: String = name.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-").chars().take(64).collect();
    let slug = slug.trim_matches('-'); if slug.is_empty() { BAD_NAME.into() } else { format!("{BAD_NAME}; try `{slug}`") }
}
/// Seconds a warned, idle holder keeps its reservation; and a client's (the shell helper's) lease.
const GRACE: u64 = 60;
pub const CLIENT_LEASE: u64 = 90;
/// A far party's lease (kind `far`: a swarm member on a linked machine holding a claim's lock here, on the swarm's home; bots/xswarm.rs). The home renews it
/// each time that machine reports; a machine out of reach this long loses the reservation, so a claim never outlives an unreachable holder for good.
pub const FAR_LEASE: u64 = 900;
/// A far party is renewed once this much of its lease is used (one LockChanged per held lock every five minutes, not one a report).
const FAR_RENEW: u64 = 300;
/// Parties that live by their lease alone (no thread of this hub stands behind them).
fn leased(kind: &str) -> bool { kind == "client" || kind == "far" }
const TICK: Duration = Duration::from_secs(15);
/// How often a waiting client's record is read when no grant wakes it (a test's waiter is woken or gives up).
const BEAT: Duration = Duration::from_secs(if cfg!(test) { 3600 } else { 1 });
/// The answer as soon as it is held: read now, at each grant (`woke`), and every `beat` in case one was missed; as it stands after `limit`.
async fn until_held<F: std::future::Future<Output = Value>>(woke: &tokio::sync::Notify, beat: Duration, limit: Duration, get: impl Fn() -> F) -> Value {
    let end = tokio::time::Instant::now() + limit;
    loop {
        let next = woke.notified(); tokio::pin!(next); next.as_mut().enable(); // before the read: a grant between the two still wakes
        let r = get().await; let now = tokio::time::Instant::now();
        if r["held"] == true || now >= end { return r }
        let _ = tokio::time::timeout_at(end.min(now + beat), next).await;
    }
}
/// A timed-out job that holds a lock: the row stays, watched, until the command really ends.
pub const TIMED_OUT: &str = "watching (timed out, still running)";

/// What the log did not take has not happened.
pub(super) const UNCHANGED: &str = "Backplane could not save it, so nothing has changed (the disk may be full)";
fn change(name: &str, l: &Lock, at: u64) -> Value { json!({"$":"LockChanged","name":name,"lock":l.json(),"at":at}) }
/// Who holds a flock on this file, from /proc/locks: {"pid","cmd","since"}. Elsewhere (no /proc), or with the holder out of sight, nobody is named.
fn who_holds(path: &std::path::Path, now: u64) -> Option<Value> {
    use crate::plat::fs::MetadataExt;
    let ino = std::fs::metadata(path).ok()?.ino(); let locks = std::fs::read_to_string("/proc/locks").ok()?;
    let pid: u32 = locks.lines().find_map(|l| { let f: Vec<&str> = l.split_whitespace().collect(); (f.get(1) == Some(&"FLOCK") && f.get(5).and_then(|d| d.rsplit(':').next()) == Some(ino.to_string().as_str())).then(|| f[4].parse().ok()).flatten() })?;
    let cmd = std::fs::read(format!("/proc/{pid}/cmdline")).map(|b| String::from_utf8_lossy(&b).replace('\0', " ").trim().to_string()).unwrap_or_default();
    Some(json!({"pid":pid,"cmd":cmd.chars().take(200).collect::<String>(),"since":now}))
}

/// The flocks this hub holds: name to (holder, the open file). The lock goes with the file, or with a job that inherited it.
pub type Guards = std::sync::Mutex<std::collections::HashMap<String, (String, std::fs::File)>>;

/// Leases renewed since the record was written (`locks_take`): name to (holder, until).
pub type Renewed = std::sync::Mutex<std::collections::HashMap<String, (String, u64)>>;

/// A lock notice queued under `work_lock` and delivered via `flush_lock_tells` after `work_lock` is released.
pub(super) struct LockTell { pub thread: String, pub name: String, pub say: String }

/// A swarm's claim of a file (bots/swarm.rs `lock_for`): its name is a hash, which nobody looks for in a list.
fn file_claim(n: &str) -> bool { n.strip_prefix("file-").is_some_and(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit())) }
impl Agents {
    async fn world_setting(&self, k: &str) -> String {
        let st = { self.world().await.st.clone() };
        st.get(k).map(|v| v.into_owned()).unwrap_or_default()
    }
    pub(super) async fn lock_get(&self, name: &str) -> Lock { Lock::read(&self.world_setting(&format!("lock.{name}")).await) }
    pub(super) async fn lock_names(&self) -> Vec<String> { bg::lines(&self.world_setting("locks.names").await) }
    async fn lease_at(&self, now: u64) -> u64 { let m: u64 = self.world_setting("locks.lease.minutes").await.parse().unwrap_or(0); now + if m == 0 { 20 } else { m } * 60 }
    fn lock_file(&self, name: &str) -> PathBuf {
        if let Some(d) = std::env::var_os("BACKPLANE_LOCK_DIR").filter(|d| !d.is_empty()) { return PathBuf::from(d).join(format!("bp-{name}.lock")) }
        if cfg!(test) { return self.hub.cfg.home.join(format!("bp-{name}.lock")) } // a test never touches the real /tmp/bp-<name>.lock
        if cfg!(unix) { PathBuf::from("/tmp").join(format!("bp-{name}.lock")) } else { std::env::temp_dir().join(format!("bp-{name}.lock")) } // /tmp: what scripts/bp-lock.sh takes
    }
    /// Take the flock for `id`, not blocking. false: someone outside holds it. A file that cannot be opened holds nobody back: the hub's own record still serialises.
    fn guard_take(&self, name: &str, id: &str) -> bool {
        let mut g = self.guards.lock().unwrap_or_else(|e| e.into_inner());
        if g.get(name).is_some_and(|(h, _)| h == id) { return true }
        g.remove(name);
        let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(self.lock_file(name)) else { return true };
        if !crate::plat::hub::lock(&f) { return false }
        g.insert(name.to_string(), (id.to_string(), f)); true
    }
    /// The unlock acts on the open file, so a stray process that inherited it from a job holds nothing back.
    fn guard_drop(&self, name: &str, id: &str) { self.renewed.lock().unwrap_or_else(|e| e.into_inner()).remove(name); let mut g = self.guards.lock().unwrap_or_else(|e| e.into_inner()); if g.get(name).is_some_and(|(h, _)| h == id) { if let Some((_, f)) = g.remove(name) { let _ = f.unlock(); } } }
    /// A descriptor of the flock for a job to inherit.
    pub fn guard_file(&self, name: &str, id: &str) -> Option<std::fs::File> { self.guards.lock().unwrap_or_else(|e| e.into_inner()).get(name).filter(|(h, _)| h == id).and_then(|(_, f)| f.try_clone().ok()) }

    /// The lock a job holds or waits for.
    pub async fn lock_of(&self, id: &str) -> Option<(String, Lock)> {
        let (st, active): (crate::ckpt::DiskMap, Vec<String>) = {
            let w = self.world().await;
            (w.st.clone(), w.active_lock_names().map(str::to_owned).collect())
        };
        active.into_iter().find_map(|n| {
            let raw = st.get(&format!("lock.{n}"));
            let l = Lock::read(raw.as_deref().unwrap_or(""));
            l.has(id).then_some((n, l))
        })
    }
    /// A new party. Holder of an empty lock with the flock free: held at once. Otherwise queued, or the head waiting on a flock outside. Writes nothing of its own: the caller commits `l`.
    pub(super) async fn lock_enter(&self, name: &str, p: Party, now: u64) -> Lock {
        let mut l = self.lock_get(name).await; let id = p.id.clone(); l.acquire(p);
        if l.owner() == id { if self.guard_take(name, &id) { l.ready = true; let at = self.lease_at(now).await; if let Some(h) = &mut l.holder { if !leased(&h.kind) { h.lease = at } } } else { l.outside = who_holds(&self.lock_file(name), now) } }
        l
    }

    /// Every lock the thread holds or waits for (as itself: its own claims, not its work's, which work_cancel frees).
    pub(super) async fn locks_drop(self: &Arc<Self>, th: &str) {
        let mut tells = vec![];
        let (st, active): (crate::ckpt::DiskMap, Vec<String>) = {
            let w = self.world().await;
            (w.st.clone(), w.active_lock_names().map(str::to_owned).collect())
        };
        let names: Vec<String> = active
            .into_iter()
            .filter(|n| Lock::read(st.get(&format!("lock.{n}")).as_deref().unwrap_or("")).has(th))
            .collect();
        for n in names {
            let _g = self.work_lock.lock().await;
            let l = self.lock_get(&n).await;
            if !l.has(th) { continue }
            if l.owner() == th { self.lock_free(&n, th, &mut tells).await; } else { self.lock_leave(&n, th).await; }
        }
        self.flush_lock_tells(tells).await;
    }
    pub async fn tool_lock_acquire(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        if crate::copy::on() { return fail(COPY_LINE) }
        let name = s(a, "name"); if !name_ok(name) { return fail(&bad_name(name)) }
        let _g = self.work_lock.lock().await;
        { let w = self.world().await; if !w.threads.get(thread).is_some_and(|t| !t.archived && !t.deleted) { return fail("unknown thread") } }
        let had = self.lock_get(name).await; if had.has(thread) { return (true, had.answer(thread)) } // a repeat keeps its place and appends nothing
        let now = now_s(); let l = self.lock_enter(name, Party { id: thread.into(), kind: "thread".into(), thread: thread.into(), note: s(a, "note").into(), since: now, lease: 0 }, now).await;
        self.commit_events(vec![change(name, &l, now)]).await;
        (true, l.answer(thread))
    }
    pub async fn tool_lock_release(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        if crate::copy::on() { return fail(COPY_LINE) }
        let mut tells = vec![];
        let name = s(a, "name"); let r = { let _g = self.work_lock.lock().await; let l = self.lock_get(name).await; if l.owner() == thread { self.lock_out(name, l, thread, vec![], &mut tells).await.map(|_| true) } else { Ok(false) } };
        self.flush_lock_tells(tells).await;
        match r { Ok(released) => (true, json!({"released":released})), Err(e) => fail(&e) }
    }
    pub async fn tool_lock_cancel(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        if crate::copy::on() { return fail(COPY_LINE) }
        let _g = self.work_lock.lock().await; let name = s(a, "name"); let l = self.lock_get(name).await; if l.position(thread) == 0 { return (true, json!({"cancelled":false})) }
        match self.lock_out(name, l, thread, vec![], &mut vec![]).await { Ok(()) => (true, json!({"cancelled":true})), Err(e) => fail(&e) }
    }
    // ---- a swarm member on a linked machine (bots/xswarm.rs): its claim's locks are taken here, on the swarm's home, the one arbiter for every machine ----
    /// `id` (`<link>~<thread>`) takes `name` or queues for it, as a thread of this hub would: {held, position, holder}. A repeat keeps its place.
    pub async fn far_lock_acquire(self: &Arc<Self>, id: &str, name: &str, note: &str) -> Value {
        if crate::copy::on() { return json!({"error":COPY_LINE}) }
        if !name_ok(name) { return json!({"error":bad_name(name)}) }
        if !crate::net::far::is(id) { return json!({"error":"not a thread of a linked machine"}) }
        let _g = self.work_lock.lock().await;
        let had = self.lock_get(name).await; if had.has(id) { return had.answer(id) }
        let now = now_s(); let l = self.lock_enter(name, Party { id: id.into(), kind: "far".into(), thread: String::new(), note: note.into(), since: now, lease: now + FAR_LEASE }, now).await;
        self.commit_events(vec![change(name, &l, now)]).await;
        l.answer(id)
    }
    /// `id` lets `name` go, held or queued for: the next in line is granted.
    pub async fn far_lock_release(self: &Arc<Self>, id: &str, name: &str) -> bool {
        if crate::copy::on() { return false }
        let mut tells = vec![];
        let done = { let _g = self.work_lock.lock().await; if self.lock_free(name, id, &mut tells).await { true } else { self.lock_leave(name, id).await } };
        self.flush_lock_tells(tells).await;
        done
    }
    /// The machine at `link` reported: every far party of its threads keeps its lease (written once `FAR_RENEW` of it is used).
    pub async fn far_lock_renew(self: &Arc<Self>, link: &str) {
        if crate::copy::on() { return }
        let prefix = format!("{link}~"); let _g = self.work_lock.lock().await; let now = now_s();
        let (st, active_names): (crate::ckpt::DiskMap, Vec<String>) = {
            let w = self.world().await;
            (w.st.clone(), w.active_lock_names().map(str::to_owned).collect())
        };
        let active: Vec<(String, Lock)> = active_names
            .into_iter()
            .map(|n| { let raw = st.get(&format!("lock.{n}")); (n, Lock::read(raw.as_deref().unwrap_or(""))) })
            .collect();
        for (name, mut l) in active {
            let mut moved = false;
            for p in l.holder.iter_mut().chain(l.waiters.iter_mut()).filter(|p| p.kind == "far" && p.id.starts_with(&prefix)) { if p.lease < now + FAR_LEASE - FAR_RENEW { p.lease = now + FAR_LEASE; moved = true } }
            if moved { self.commit_events(vec![change(&name, &l, now)]).await }
        }
    }
    /// Who has `name` now: (holder, granted, the queue), for a claim's state on the board.
    pub async fn lock_parties(&self, name: &str) -> (String, bool, Vec<String>) { let l = self.lock_get(name).await; (l.owner().to_string(), l.ready, l.waiters.iter().map(|p| p.id.clone()).collect()) }
    /// What the caller holds or waits for comes first, then its project's, then the rest, each by name: a cut page loses the locks that matter least to it.
    pub async fn tool_lock_list(&self, thread: &str, args: &Value) -> (bool, Value) {
        let page = super::mcp::page::Page::new(args);
        let name = s(args, "name");
        if !name.is_empty() && !name_ok(name) { return fail(&bad_name(name)) }
        let query = s(args, "query").trim().to_ascii_lowercase();
        // The locks in use, each with how near it is to the caller.
        let (st, active): (crate::ckpt::DiskMap, std::collections::HashMap<String, u8>) = {
            let w = self.world().await;
            let home = w.threads.get(thread).map_or("", |t| t.project.as_str());
            let at_home = |t: &str| !home.is_empty() && w.threads.get(t).is_some_and(|t| t.project == home);
            let near = |n: &str| {
                let l = Lock::read(w.st.get(&format!("lock.{n}")).as_deref().unwrap_or(""));
                let any = |f: &dyn Fn(&Party) -> bool| l.holder.iter().chain(&l.waiters).any(f);
                if any(&|p| p.id == thread || p.thread == thread) { 0 } else if any(&|p| at_home(&p.thread)) { 1 } else { 2 }
            };
            (w.st.clone(), w.active_lock_names().map(|n| (n.to_owned(), near(n))).collect())
        };
        let mut names = if !name.is_empty() {
            // An exact lookup includes an idle lock without scanning the history.
            if st.get(&format!("lock.{name}")).map_or(true, |s| s.is_empty()) { vec![] } else { vec![name.to_string()] }
        } else if args["includeIdle"] == true || !query.is_empty() {
            let raw_names = st.get("locks.names");
            bg::lines(raw_names.as_deref().unwrap_or("")).into_iter().filter(|n| n.to_ascii_lowercase().contains(&query)).collect()
        } else {
            active.keys().cloned().collect()
        };
        names.sort_unstable();
        // The free ones last, so they never push one in use off the page.
        // Of the same nearness, a lock with a name of its own goes before a swarm's claim of a file.
        names.sort_by_key(|n| { let near = active.get(n).copied().unwrap_or(u8::MAX); (near, near > 0 && file_claim(n)) });
        let total = names.len();
        let records = names.into_iter().skip(page.offset).take(page.limit).map(|n| {
            let raw = st.get(&format!("lock.{n}")).map(|s| s.into_owned()).unwrap_or_default();
            (n, raw)
        }).collect::<Vec<_>>();
        // One post claims many files: the holder is told whole once, then by the row that has it.
        let mut told = std::collections::HashMap::<String, String>::new();
        let rows = records.into_iter().map(|(n, raw)| {
            let mut lock = Lock::read(&raw);
            let count = lock.waiters.len();
            let start = if name.is_empty() { 0 } else {
                args["waiterOffset"].as_u64().unwrap_or(0).min(count as u64) as usize
            };
            // A work note can be an entire shell script. Bound unusually
            // large queues separately so a single lock cannot hide the rest.
            lock.waiters = lock.waiters.into_iter().skip(start).take(8).collect();
            let next = start + lock.waiters.len();
            let mut shortened = false;
            for party in lock.holder.iter_mut().chain(&mut lock.waiters) {
                if party.note.len() > 256 {
                    party.note = party.note.chars().take(120).collect::<String>() + "…";
                    shortened = true;
                }
            }
            let mut row = lock.json();
            if lock.holder.is_some() {
                match told.entry(row["holder"].to_string()) {
                    std::collections::hash_map::Entry::Occupied(e) => row["holder"] = json!({"sameAs":e.get()}),
                    std::collections::hash_map::Entry::Vacant(e) => { e.insert(n.clone()); }
                }
            }
            row["name"] = json!(n);
            if shortened { row["notesTruncated"] = json!(true); }
            if next < count {
                row["waiterCount"] = json!(count);
                row["nextWaiterOffset"] = json!(next);
            }
            row
        });
        (true, page.answer("locks", total, rows, |row| json!({
            "name":row["name"], "ready":row["ready"], "holderId":row["holder"]["id"],
            "waiterCount":row["waiterCount"].as_u64().unwrap_or_else(|| row["waiters"].as_array().map_or(0, |v| v.len() as u64)),
            "truncated":true
        })))
    }
    /// The shell helper's calls (scripts/bp-lock.sh): `acquire` and `renew` keep a lease of CLIENT_LEASE seconds, `status` reads; a client the record no longer holds is queued again and told so. `wait` long-polls on this connection only.
    pub async fn lock_http(self: &Arc<Self>, op: &str, a: &Value) -> Value {
        if crate::copy::on() { return json!({"error":COPY_LINE}) }
        let (name, holder) = (s(a, "name"), s(a, "holder")); if !name_ok(name) { return json!({"error":bad_name(name)}) }
        if !holder.starts_with("pid:") { return json!({"error":"holder must begin pid:"}) }
        let now = now_s();
        if op == "release" {
            let mut tells = vec![];
            let released = { let _g = self.work_lock.lock().await; self.lock_free(name, holder, &mut tells).await };
            self.flush_lock_tells(tells).await;
            return json!({"released":released})
        }
        let mut r = { let _g = self.work_lock.lock().await; match op {
            "cancel" => return json!({"cancelled":self.lock_leave(name, holder).await}),
            _ => {
                let mut l = self.lock_get(name).await; let lost = !l.has(holder);
                if lost { l = self.lock_enter(name, Party { id: holder.into(), kind: "client".into(), thread: String::new(), note: s(a, "note").into(), since: now, lease: now + CLIENT_LEASE }, now).await; self.commit_events(vec![change(name, &l, now)]).await }
                else if op != "status" { for p in l.holder.iter_mut().chain(l.waiters.iter_mut()).filter(|p| p.id == holder) { p.lease = now + CLIENT_LEASE } self.commit_events(vec![change(name, &l, now)]).await }
                let mut v = l.answer(holder); if lost && op != "acquire" { v["requeued"] = json!(true) } v } } };
        if a["wait"].as_bool().unwrap_or(false) && r["held"] != true { r = until_held(&self.lock_woke, BEAT, Duration::from_secs(25), || async { self.lock_get(name).await.answer(holder) }).await }
        r
    }
    /// Every lock in `names` for the client `holder`, or none of them, in one record write. One it holds already is renewed in memory: a mirror holds thousands and
    /// renews them all the time, and a restart gives every client a fresh lease anyway (`locks_extend`). When one is someone else's, nothing more is taken and nothing queued for, and `holder` and `lock` say whose and which.
    pub async fn locks_take(self: &Arc<Self>, holder: &str, names: &[String], note: &str) -> Value {
        if crate::copy::on() { return json!({"error":COPY_LINE}) }
        if !holder.starts_with("pid:") { return json!({"error":"holder must begin pid:"}) }
        if let Some(n) = names.iter().find(|n| !name_ok(n)) { return json!({"error":bad_name(n)}) }
        let _g = self.work_lock.lock().await; let now = now_s(); let lease = now + CLIENT_LEASE;
        let st = { self.world().await.st.clone() };
        let had: Vec<Lock> = names.iter().map(|n| Lock::read(st.get(&format!("lock.{n}")).as_deref().unwrap_or(""))).collect();
        // first, and also when another name is refused: the open editor must not lose the board it draws because an agent makes a new one beside it
        { let mut g = self.renewed.lock().unwrap_or_else(|e| e.into_inner()); for (n, l) in names.iter().zip(&had) { if l.owner() == holder && l.ready { g.insert(n.clone(), (holder.into(), lease)); } } }
        let (mut ev, mut taken) = (vec![], vec![]);
        for (name, mut l) in names.iter().zip(had) {
            let mine = l.owner() == holder;
            if mine && l.ready { continue }
            let by = if !mine && !l.idle() { l.owner().to_string() } else if !self.guard_take(name, holder) { "another program".into() } else { String::new() };
            if !by.is_empty() { for n in taken { self.guard_drop(n, holder) } return json!({"held":false,"holder":by,"lock":name}) }
            taken.push(name);
            if !mine { l.acquire(Party { id: holder.into(), kind: "client".into(), thread: String::new(), note: note.into(), since: now, lease }) }
            l.ready = true; l.outside = None;
            ev.push(change(name, &l, now));
        }
        if !ev.is_empty() { self.commit_events(ev).await }
        json!({"held":true,"holder":holder})
    }
    /// `holder` lets go of those of `names` it holds, in one record write; whoever waits for one is granted it.
    pub async fn locks_let_go(self: &Arc<Self>, holder: &str, names: &[String]) -> Value {
        if crate::copy::on() { return json!({"error":COPY_LINE}) }
        let mut tells = vec![]; let mut released = 0;
        {
            let _g = self.work_lock.lock().await; let now = now_s(); let (mut ev, mut next) = (vec![], vec![]);
            let st = { self.world().await.st.clone() };
        let had: Vec<Lock> = names.iter().map(|n| Lock::read(st.get(&format!("lock.{n}")).as_deref().unwrap_or(""))).collect();
            for (name, mut l) in names.iter().zip(had) {
                if !l.release(holder) { continue }
                self.guard_drop(name, holder); released += 1; if l.holder.is_some() { next.push(name) } ev.push(change(name, &l, now));
            }
            if !ev.is_empty() { self.commit_events(ev).await }
            for name in next { self.lock_grant(name, &mut tells).await }
        }
        self.flush_lock_tells(tells).await;
        json!({"released":released})
    }
    /// The holder `id` lets go: the next in line is granted. Under `work_lock`. false for anyone but the holder.
    /// Any thread notifications are queued into `tells` and must be delivered via `flush_lock_tells` AFTER `work_lock` is dropped.
    pub(super) async fn lock_free(self: &Arc<Self>, name: &str, id: &str, tells: &mut Vec<LockTell>) -> bool {
        let mut l = self.lock_get(name).await; if !l.release(id) { return false }
        self.guard_drop(name, id); self.commit_events(vec![change(name, &l, now_s())]).await; self.lock_grant(name, tells).await; true
    }
    /// `id` leaves the queue. Under `work_lock`.
    pub(super) async fn lock_leave(self: &Arc<Self>, name: &str, id: &str) -> bool {
        let mut l = self.lock_get(name).await; if !l.cancel(id) { return false }
        self.commit_events(vec![change(name, &l, now_s())]).await; self.lock_words(name, &l).await; true
    }
    /// `id` gives the lock back or leaves its queue, with `ev` in the same commit, as somebody asked and is told: not stored, nothing has changed. Under `work_lock`.
    pub(super) async fn lock_out(self: &Arc<Self>, name: &str, mut l: Lock, id: &str, mut ev: Vec<Value>, tells: &mut Vec<LockTell>) -> Result<(), String> {
        let held = l.owner() == id; if held { l.release(id); } else { l.cancel(id); }
        ev.push(change(name, &l, now_s())); self.stored(ev).await.map_err(|_| UNCHANGED.to_string())?;
        if held { self.guard_drop(name, id); self.lock_grant(name, tells).await } else { self.lock_words(name, &l).await } Ok(())
    }
    /// A queued job's row says where it stands (Locks.wait).
    async fn lock_words(&self, name: &str, l: &Lock) {
        for (i, p) in l.waiters.iter().enumerate().filter(|(_, p)| p.kind == "work") {
            let rows = self.rows_of(&p.thread).await; let word = wait_word(name, i + 1);
            if rows.iter().any(|r| bg::field(r, 0) == bg::clean(&p.id) && queued_row(&bg::doing(r)) && bg::doing(r) != word) { self.put_rows(&p.thread, &bg::set(&rows, &p.id, &word)).await }
        }
    }
    /// The holder is told its lock is its own, once: `ready` is written before anything else, so a retry finds nothing to do. One held back by a flock outside stays not ready for the tick to retry.
    /// A holder that is gone is skipped: the next in line comes up in the same pass. Under `work_lock`.
    pub(super) async fn lock_grant(self: &Arc<Self>, name: &str, tells: &mut Vec<LockTell>) {
        loop {
            let mut l = self.lock_get(name).await; self.lock_words(name, &l).await;
            let Some(p) = l.holder.clone() else { return }; if l.ready { return }
            if !self.party_live(name, &p, now_s()).await { l.promote(); self.commit_events(vec![change(name, &l, now_s())]).await; continue }
            let now = now_s();
            if !self.guard_take(name, &p.id) {
                let o = who_holds(&self.lock_file(name), now); let same = |a: &Option<Value>, b: &Option<Value>| a.as_ref().map(|v| &v["pid"]) == b.as_ref().map(|v| &v["pid"]);
                if !same(&o, &l.outside) { l.outside = o; self.commit_events(vec![change(name, &l, now)]).await }
                if p.kind == "work" { let rows = self.rows_of(&p.thread).await; let word = wait_word(name, 0); if rows.iter().any(|r| bg::field(r, 0) == bg::clean(&p.id) && bg::doing(r) != word) { self.put_rows(&p.thread, &bg::set(&rows, &p.id, &word)).await } }
                return
            }
            l.ready = true; l.outside = None;
            // a whole lease from the grant on, whoever it is: what is left of the one it waited with may end before a holder renews for the first time
            let at = match p.kind.as_str() { "far" => now + FAR_LEASE, "client" => now + CLIENT_LEASE, _ => self.lease_at(now).await };
            if let Some(h) = &mut l.holder { h.lease = at }
            match p.kind.as_str() {
                "work" => self.work_granted(name, &p, &l, now).await,
                "thread" => { self.commit_events(vec![change(name, &l, now)]).await; tells.push(LockTell { thread: p.thread.clone(), name: name.into(), say: format!("Lock {name} is yours (waited {}). Release it with lock_release when done.", age(now, p.since)) }); }
                _ => self.commit_events(vec![change(name, &l, now)]).await,
            }
            self.lock_woke.notify_waiters(); // written first: who looks now finds the grant
            return
        }
    }
    /// A queued job's turn: its row and the grant in one commit, then the launch. Its timeout starts now: the queue does not eat it.
    async fn work_granted(self: &Arc<Self>, name: &str, p: &Party, l: &Lock, now: u64) {
        let rows = self.rows_of(&p.thread).await; let Some(r) = rows.iter().find(|r| bg::field(r, 0) == bg::clean(&p.id)).cloned() else { return };
        let dl = match work::deadline(&r) { 0 => 0, d => now + d.saturating_sub(p.since) };
        let nr: Vec<String> = rows.iter().map(|x| if bg::field(x, 0) == bg::clean(&p.id) { work::row(&p.id, "launching", &bg::work_title(x), "run", &work::target(x), "-", dl) } else { x.clone() }).collect();
        self.commit_events(vec![change(name, l, now), self.rows_event(&p.thread, &nr)]).await;
        let cwd = self.world().await.cwd(&p.thread); self.work_launch(&p.thread, &p.id, work::target(&r), cwd, dl, Some(name));
    }
    /// Deliver deferred lock notifications after `work_lock` has been dropped (`lock_tell` calls `inbound` -> mailroom -> `bots.world`).
    pub(super) async fn flush_lock_tells(self: &Arc<Self>, tells: Vec<LockTell>) {
        for t in tells { self.lock_tell(&t.thread, &t.name, &t.say).await; }
    }
    /// The hub's word to a thread about its lock, under the lock's own name; a stopped thread is told without being woken.
    /// NEVER call while holding `work_lock`: `inbound` takes `bots.world` through the mailroom.
    pub(super) async fn lock_tell(self: &Arc<Self>, th: &str, name: &str, say: &str) {
        let (live, stopped) = { let w = self.world().await; (w.threads.get(th).is_some_and(|t| !t.archived && !t.deleted), w.threads.get(th).is_some_and(|t| t.turn == "interrupted")) };
        if !live { return }
        let msg = format!("t:lock:{}", super::hub_id("l", now_s(), self.seq_n())); let from = format!("lock:{name}");
        let post = json!({"$":"MessagePosted","thread":th,"msg":msg,"role":"system","text":say,"at":now_s()});
        if stopped { self.commit_events(vec![post]).await } else if self.inbound("system", th, &msg, say, (from, "system".into(), "lock".into()), vec![]).await.is_err() { self.commit_events(vec![post]).await }
    }
    /// Locks.live (sync helper on an already-acquired `World` guard using only in-memory indexes — zero DiskMap I/O under `agents.world`).
    fn party_live_with(&self, w: &super::world::World, name: &str, p: &Party, now: u64) -> bool {
        if leased(&p.kind) { return p.lease > now || self.renewed.lock().unwrap_or_else(|e| e.into_inner()).get(name).is_some_and(|(h, until)| *h == p.id && *until > now) }
        if !w.threads.get(&p.thread).is_some_and(|t| !t.archived && !t.deleted) { return false }
        if p.kind != "work" { return true }
        w.watch_nonempty.get(&p.thread).is_some_and(|raw| bg::lines(raw).iter().any(|r| bg::field(r, 0) == bg::clean(&p.id) && !bg::ended(r)))
    }
    /// Locks.live: a thread's party while its thread is live, a job's while its row is open, a client's while its lease runs.
    async fn party_live(&self, name: &str, p: &Party, now: u64) -> bool {
        if leased(&p.kind) { return p.lease > now || self.renewed.lock().unwrap_or_else(|e| e.into_inner()).get(name).is_some_and(|(h, until)| *h == p.id && *until > now) }
        let w = self.world().await;
        self.party_live_with(&w, name, p, now)
    }
    /// Locks.lease.busy: a running turn, or work of its own at work (uses in-memory indexes, zero DiskMap I/O under `agents.world`).
    pub(super) async fn party_busy(&self, p: &Party) -> bool {
        let w = self.world().await;
        w.running(&p.thread)
            || w.watch_nonempty.get(&p.thread).is_some_and(|raw| bg::lines(raw).iter().any(|r| !bg::ended(r)))
            || w.bg_nonempty.get(&p.thread).is_some_and(|raw| bg::running(&bg::lines(raw)) > 0)
    }

    /// One pass over the locks: parties that are gone leave, leases are walked, a grant held back is tried again.
    pub async fn locks_tick(self: &Arc<Self>) {
        if crate::copy::on() { return }
        let mut tells = vec![];
        {
            let _g = self.work_lock.lock().await; let now = now_s();
            // Clone CoW DiskMap + active lock names under a brief lock, read lock records off-lock,
            // then evaluate `party_live_with` using only in-memory indexes (zero DiskMap I/O under `agents.world`).
            let (st, active_names): (crate::ckpt::DiskMap, Vec<String>) = {
                let w = self.world().await;
                (w.st.clone(), w.active_lock_names().map(str::to_owned).collect())
            };
            let loaded: Vec<(String, Lock)> = active_names
                .into_iter()
                .filter_map(|name| {
                    let l = Lock::read(st.get(&format!("lock.{name}")).as_deref().unwrap_or(""));
                    (!l.idle()).then_some((name, l))
                })
                .collect();
            let active: Vec<(String, Lock, Lock)> = if loaded.is_empty() {
                Vec::new()
            } else {
                let w = self.world().await;
                let mut out = Vec::with_capacity(loaded.len());
                for (name, l) in loaded {
                    let mut n = l.clone();
                    n.waiters.retain(|p| self.party_live_with(&w, &name, p, now));
                    let gone = match &n.holder { Some(h) if !self.party_live_with(&w, &name, h, now) => Some(h.id.clone()), _ => None };
                    if let Some(id) = &gone { n.release(id); self.guard_drop(&name, id); }
                    out.push((name, l, n));
                }
                out
            };
            let mut free = vec![]; // locks nobody holds any more, written at once: a mirror that went away leaves one for each of its documents
            for (name, l, mut n) in active {
                if n.holder.is_none() { if n != l { free.push(change(&name, &n, now)) } continue }
                if n != l { self.commit_events(vec![change(&name, &n, now)]).await }
                if n.holder.is_some() && !n.ready { self.lock_grant(&name, &mut tells).await; continue }
                let Some(h) = n.holder.clone() else { continue };
                if h.kind != "work" && !self.guards.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&name) && !self.guard_take(&name, &h.id) { let o = who_holds(&self.lock_file(&name), now); if n.outside.is_none() && o.is_some() { n.outside = o; self.commit_events(vec![change(&name, &n, now)]).await } } // a restart lost the flock of a thread's lock
                if super::design::doc_lock_idle(self, &name, &h, now, &mut tells).await { continue } // a document's lock goes with its holder's turn
                if !leased(&h.kind) { self.lock_lease(&name, &n, &h, now, &mut tells).await }
            }
            if !free.is_empty() { self.commit_events(free).await }
        }
        self.flush_lock_tells(tells).await;
    }
    /// Lease policy never stops a process or moves exclusion off busy work: a stale holder is warned once, and only an idle one is released, a grace after the warning.
    async fn lock_lease(self: &Arc<Self>, name: &str, l: &Lock, h: &Party, now: u64, tells: &mut Vec<LockTell>) {
        if h.lease == 0 { let mut n = l.clone(); let at = self.lease_at(now).await; if let Some(x) = &mut n.holder { x.lease = at } self.commit_events(vec![change(name, &n, now)]).await; return }
        if !lease_expired(h.lease, now) { return }
        let key = format!("lock.warning.{name}"); let warned: Value = serde_json::from_str(&self.world_setting(&key).await).unwrap_or(Value::Null);
        if !(warned["owner"] == json!(h.id) && warned["lease"] == json!(h.lease)) {
            self.commit_events(vec![json!({"$":"SettingSet","key":key,"value":json!({"owner":h.id,"lease":h.lease,"at":now}).to_string(),"at":now})]).await;
            tells.push(LockTell { thread: h.thread.clone(), name: name.into(), say: format!("Lock {name} has no recent progress heartbeat. Report progress or release it. Busy work keeps its lock; an idle reservation is released after a 60-second warning grace period.") });
            return
        }
        if now < warned["at"].as_u64().unwrap_or(now) + GRACE || self.party_busy(h).await { return }
        let waiters = l.waiters.clone();
        if !self.lock_free(name, &h.id, tells).await { return }
        tells.push(LockTell { thread: h.thread.clone(), name: name.into(), say: format!("Lock {name} lease expired after the warning grace period while you had no running turn or owned work; the reservation was released.") });
        for p in waiters.iter().filter(|p| p.kind != "client" && !p.thread.is_empty()) { tells.push(LockTell { thread: p.thread.clone(), name: name.into(), say: format!("Lock {name} had a stale idle holder; its lease was released. Your FIFO position is preserved.") }); }
    }
    /// After a restart every client gets a fresh lease: the downtime must not cost a live helper its place.
    async fn locks_extend(&self) {
        let _g = self.work_lock.lock().await; let now = now_s();
        let (st, active_names): (crate::ckpt::DiskMap, Vec<String>) = {
            let w = self.world().await;
            (w.st.clone(), w.active_lock_names().map(str::to_owned).collect())
        };
        let mut active: Vec<(String, Lock)> = Vec::new();
        for name in active_names {
            let l = Lock::read(st.get(&format!("lock.{name}")).as_deref().unwrap_or(""));
            if l.holder.iter().chain(l.waiters.iter()).any(|p| leased(&p.kind)) {
                active.push((name, l));
            }
        }
        let mut ev = vec![];
        for (name, mut l) in active {
            for p in l.holder.iter_mut().chain(l.waiters.iter_mut()).filter(|p| leased(&p.kind)) { p.lease = now + if p.kind == "far" { FAR_LEASE } else { CLIENT_LEASE } } // (every one of these has such a party)
            ev.push(change(&name, &l, now));
        }
        if !ev.is_empty() { self.commit_events(ev).await }
    }
    /// At start, and every TICK after. What the log says is the truth: a restart with a holder and waiters goes on from it.
    pub fn locks_start(self: &Arc<Self>) {
        if crate::copy::on() { return }
        let me = self.clone(); tokio::spawn(async move {
            me.locks_extend().await;
            loop {
                if !me.lock_tick_manual.load(std::sync::atomic::Ordering::SeqCst) { me.locks_tick().await }
                me.lock_ticks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                tokio::time::sleep(TICK).await
            }
        });
    }
}

/// `/lock/<op>`: loopback HTTP for shell helpers, behind the hub's pairing credential like every other route.
pub struct Http(pub Arc<Agents>);
impl crate::api::HttpHandler for Http {
    fn routes(&self) -> &'static [&'static str] { &["/lock/acquire", "/lock/status", "/lock/renew", "/lock/release", "/lock/cancel"] }
    fn takes_body(&self) -> bool { true }
    fn call<'a>(&'a self, _hub: &'a Arc<crate::hub::Hub>, _req: &'a crate::auth::Req) -> crate::api::Fut<'a, crate::api::HttpReply> { Box::pin(async { crate::api::HttpReply::text("405 Method Not Allowed", "POST only") }) }
    fn call_body<'a>(&'a self, _hub: &'a Arc<crate::hub::Hub>, req: &'a crate::auth::Req, mut body: crate::api::Body<'a>) -> crate::api::Fut<'a, crate::api::HttpReply> {
        Box::pin(async move {
            use tokio::io::AsyncReadExt;
            if req.method != "POST" { return crate::api::HttpReply::text("405 Method Not Allowed", "POST only") }
            if body.len > 4096 { return crate::api::HttpReply::text("413 Payload Too Large", "too long") }
            let _ = body.proceed().await; let mut b = vec![]; if body.read_to_end(&mut b).await.is_err() { return crate::api::HttpReply::text("400 Bad Request", "no body") }
            let a: Value = serde_json::from_slice(&b).unwrap_or(Value::Null);
            let op = req.target.split('?').next().unwrap_or("").rsplit('/').next().unwrap_or("");
            crate::api::HttpReply::ok("application/json", self.0.lock_http(op, &a).await.to_string().into_bytes())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
    /// On the test clock: what `until_held` answered, after how many ms, and how often it read. The lock is granted at `at` ms.
    async fn waited(at: u64, said: bool) -> (bool, u128, u64) {
        let (woke, reads, t0) = (tokio::sync::Notify::new(), AtomicU64::new(0), tokio::time::Instant::now());
        let get = || async { reads.fetch_add(1, SeqCst); json!({"held": t0.elapsed().as_millis() as u64 >= at}) };
        let grant = async { tokio::time::sleep(Duration::from_millis(at)).await; if said { woke.notify_waiters() } std::future::pending::<()>().await };
        let r = tokio::select! { r = until_held(&woke, Duration::from_secs(1), Duration::from_secs(25), get) => r, _ = grant => unreachable!() };
        (r["held"] == true, t0.elapsed().as_millis(), reads.load(SeqCst))
    }
    #[tokio::test(start_paused = true)] async fn a_grant_ends_the_wait_at_once() { assert_eq!(waited(130, true).await, (true, 130, 2)); }
    #[tokio::test(start_paused = true)] async fn a_grant_nobody_told_is_found_by_the_next_beat() { assert_eq!(waited(1130, false).await, (true, 2000, 3)); }
    #[tokio::test(start_paused = true)] async fn a_wait_gives_up_after_its_limit() { assert_eq!(waited(60_000, false).await, (false, 25_000, 26)); }
    #[tokio::test(start_paused = true)] async fn a_grant_while_it_reads_is_not_missed() {
        let (woke, t0, n) = (tokio::sync::Notify::new(), tokio::time::Instant::now(), AtomicU64::new(0));
        // the first read says no, and the grant comes before the wait begins
        let r = until_held(&woke, Duration::from_secs(1), Duration::from_secs(25), || async { let k = n.fetch_add(1, SeqCst); if k == 0 { woke.notify_waiters() } json!({"held": k > 0}) }).await;
        assert_eq!((r["held"] == true, t0.elapsed().as_millis()), (true, 0));
    }
}
