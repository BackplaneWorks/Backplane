//! `/far/rpc`: a request about a thing on another of the owner's machines.
//!
//! Asking side (`Router`, installed with `Hub::set_far_router`): a client's request whose params name `<link>~<id>` (or `on`) goes to that machine as a signed
//! POST and the owner's reply comes back with the caller's request id and the thread ids made ours. It goes only to one of the owner's own machines with sync on
//! (`Far.own.id`), and only the methods of `Fr.methods`; anything else is told "that is done on its own machine" (law far_no_delete: thread.delete is not one).
//!
//! Owning side (`RpcRoutes`): the same signature check and owner-only gate as `/far/log`; then `owner.mail` goes to the bots lane's `Bots::owner_received`; a
//! request of `Fr.methods` runs as a local client's request, only when it is about something this hub shares (`Fr.allowed`, `Feed::allowed`); everything else is
//! refused 403. The same signed owner link carries the uberbot op exchange.
//!
//! `OwnerLink` (the bots lane's transport for `owner.mail`): a signed POST of the request to a linked machine, only to one of the owner's own.
use super::{far, kept::{self, Kept}, fartype::{typed, Typing}, farsend::{self, Outbox}, farsync::FarSync, peering::PReq};
use crate::{api::{Fut, FarRouter, HttpHandler, HttpReply}, bots::mail::owner::OwnerLink, hub::{Conn, Hub}};
use serde_json::{json, Value};
use std::sync::{atomic::{AtomicU64, Ordering::Relaxed}, Arc};

static NONCE: AtomicU64 = AtomicU64::new(0);
fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
/// `Fr.nonced`: a body of its own, so two equal requests in one second are two signed bodies, not a replay of one
pub(super) fn nonced(body: &str) -> String { format!("{{\"n\":{},{}", Value::String(format!("{}.{}", now(), NONCE.fetch_add(1, Relaxed))), &body[1..]) }

pub(crate) fn unavailable(code: u16) -> bool { matches!(code, 0 | 502 | 503 | 504) }

/// One signed POST to `link`'s /far/rpc: (status, body); status 0 when it could not be made (no address, away, a copy).
pub(super) async fn post(sync: &FarSync, hub: &Arc<Hub>, link: &str, body: &str) -> (u16, String) { post_numbered(sync, hub, link, &nonced(body)).await }
/// `post` of a body that has its number (`nonced`): sent again with the same one, the owner runs it once (net/once.rs).
async fn post_numbered(sync: &FarSync, hub: &Arc<Hub>, link: &str, body: &str) -> (u16, String) {
    let url = sync.peering.table.with(|p| p.url(link));
    if url.is_empty() { return (0, String::new()) }
    let r = super::botnet::to_peer(&hub.cfg.home, &url, link, now(), "/far/rpc", true, body).await;
    told(hub, link, r).await
}
/// `post` for what must not be done twice: one road is taken, once. Only an owner that runs it once (net/once.rs) is asked again over the other one.
pub(super) async fn post_once(sync: &FarSync, hub: &Arc<Hub>, link: &str, body: &str) -> (u16, String) {
    let url = sync.peering.table.with(|p| p.url(link));
    if url.is_empty() { return (0, String::new()) }
    let body = nonced(body);
    if let Some(r) = super::peerws::call_once(&hub.cfg.home, link, "/far/rpc", &body).await {
        if r.is_some() || !super::peerver::has_feature(&hub.cfg.home, link, super::peerver::ONCE) { return r.unwrap_or_default() }
    }
    let r = super::botnet::web(&hub.cfg.home, &url, link, &super::botnet::peer_secret(&hub.cfg.home, link), now(), "/far/rpc", true, &body).await;
    told(hub, link, r).await
}
async fn told(hub: &Arc<Hub>, link: &str, r: super::botnet::Resp) -> (u16, String) {
    // the link's own answer says whether that machine is up, at once (the sidebar's "desktop is off"; mirror.rs also asks each minute),
    // unless the peer announced a planned restart (`peer_draining`) whose grace window has not yet expired.
    if !unavailable(r.code) { hub.mirrors().set_unlisted(link, r.code == 401 && r.body.trim() == super::peering::UNLISTED) }
    let away = unavailable(r.code) && !super::peerws::is_draining(&hub.cfg.home, link);
    hub.mirrors().set_away(link, away); hub.mirrors().publish(hub).await;
    (r.code, r.body)
}
fn err(id: &Value, e: &str) -> Vec<Value> { vec![json!({"t":"reply","id":id,"ok":false,"error":e})] }

#[cfg(test)]
mod tests;

/// Requests to other machines one connection may have waiting at once (more are told so, at once).
const IN_FLIGHT: usize = 8;
/// Where a window's viewers are drawn: client -> (the link of the machine it watches, that watch's root over there).
type Watching = Arc<std::sync::Mutex<std::collections::HashMap<u64, (String, String)>>>;
/// The last remote watch request per client (`client -> (link, method, local_params)`) so `/far/ws` reconnects can replay it automatically.
type LastWatch = Arc<std::sync::Mutex<std::collections::HashMap<u64, (String, String, Value)>>>;
pub struct Router { sync: Arc<FarSync>, copy: bool, waiting: Arc<std::sync::Mutex<std::collections::HashMap<u64, usize>>>, typing: Arc<Typing>, kept: Arc<Kept>, watching: Watching, last_watch: LastWatch, pulling: Arc<std::sync::Mutex<std::collections::HashSet<u64>>>, hub: Arc<std::sync::OnceLock<std::sync::Weak<Hub>>>,
    /// a person's messages to threads elsewhere that have not reached their machine yet (net/farsend.rs), and whether its worker runs
    pub out: Arc<Outbox>, working: std::sync::atomic::AtomicBool }
impl Router {
    /// `copy`: a hub on a copy of a log reaches no other machine: a request about a thing elsewhere is answered with an error here and no connection is made
    #[cfg(test)]
    pub fn with_copy(sync: Arc<FarSync>, copy: bool) -> Router { Router::with_outbox(sync, copy, Outbox::open(None)) }
    pub fn with_outbox(sync: Arc<FarSync>, copy: bool, out: Arc<Outbox>) -> Router { Router { sync, copy, waiting: Default::default(), typing: Default::default(), kept: Default::default(), watching: Default::default(), last_watch: Default::default(), pulling: Default::default(), hub: Default::default(), out, working: Default::default() } }
    fn remember_hub(&self, hub: &Arc<Hub>) { let _ = self.hub.set(Arc::downgrade(hub)); }
    /// Start the worker that posts the held messages (once): at startup, for what a restart left held, and on the first message held.
    pub fn work(&self, hub: &Arc<Hub>) {
        self.remember_hub(hub);
        if self.copy || self.working.swap(true, Relaxed) { return }
        tokio::spawn(send_held(self.sync.clone(), Arc::downgrade(hub), self.out.clone()));
    }
    /// The machine a window's viewer read goes to: the one named by its params, else the one its watch is on (a read about a piece it tapped names only the plot's key).
    fn viewer_link(&self, client: u64, m: &str, p: &Value) -> String {
        let named = far::params_link(p);
        if !named.is_empty() || m == "kicad.watch" || m == "kicad.watch.set" { return named }
        let w = self.watching.lock().unwrap();
        let Some((link, root)) = w.get(&client) else { return String::new() };
        let on_root = p["key"].as_str().map_or(false, |k| k.split('|').nth(1) == Some(root.as_str())) || p["root"].as_str() == Some(root.as_str());
        if on_root { link.clone() } else { String::new() }
    }
}
/// The window left what it had open on `link`. Whether it only went away (a phone in the background, a connection that dropped) is told too: then its
/// terminals are kept there for a while. What the person closes is stopped by a request of its own.
fn spawn_drop(sync: Arc<FarSync>, hub: Arc<Hub>, link: String, client: u64) { drop_then(sync, hub, link, client, ()) }
/// `told` is let go when that machine has it.
fn drop_then<T: Send + 'static>(sync: Arc<FarSync>, hub: Arc<Hub>, link: String, client: u64, told: T) {
    let body = json!({"id": 0, "m": "viewer.drop", "p": {"sub": client, "keep": !hub.is_attached(client)}}).to_string();
    tokio::spawn(async move {
        let _ = post(&sync, &hub, &link, &body).await;
        drop(told);
    });
}
/// Forward what the owning machine pushed to this window (plot frames and the like) until the window leaves, looks elsewhere, or `/far/ws` takes over.
fn pull_loop(sync: Arc<FarSync>, hub: Arc<Hub>, watching: Watching, pulling: Arc<std::sync::Mutex<std::collections::HashSet<u64>>>, client: u64, link: String) {
    tokio::spawn(async move {
        let body = json!({"id": 0, "m": "viewer.pull", "p": {"sub": client}}).to_string();
        let mut failed = 0;
        let mut handed_to_ws = false;
        loop {
            let here = watching.lock().unwrap().get(&client).map_or(false, |(l, _)| *l == link);
            if !here || !hub.is_attached(client) { break }
            if super::peerws::open(&hub.cfg.home, &link) {
                handed_to_ws = true;
                break;
            }
            let (code, text) = post(&sync, &hub, &link, &body).await;
            // A sign-in page can also be a 200. Only a real pull, even
            // one with no frames this time, clears the failure count.
            let reply = if code == 200 { serde_json::from_str::<Value>(&text).ok() } else { None };
            let Some(v) = reply.filter(|v| v["frames"].is_array()) else {
                failed += 1;
                if failed > 4 || code == 403 || code == 404 { break }
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                continue;
            };
            failed = 0;
            for f in super::farview::frames_of(&v) { match f { crate::hub::Out::Value(j) => { hub.push(client, term_here(j, &link)); } crate::hub::Out::Raw(b) => { hub.push_raw(client, b); } crate::hub::Out::Close => {} } }
            if v["gone"] == true { break }
        }
        pulling.lock().unwrap().remove(&client);
        let still_watching_link = watching.lock().unwrap().get(&client).is_some_and(|(l, _)| *l == link);
        if !handed_to_ws && (!hub.is_attached(client) || !still_watching_link) {
            let _ = post(&sync, &hub, &link, &json!({"id": 0, "m": "viewer.drop", "p": {"sub": client, "keep": !hub.is_attached(client)}}).to_string()).await;
        }
    });
}
/// A terminal frame of the owning machine names its thread by that machine's id: here it is `<link>~<id>`, the thread the window shows.
fn term_here(mut j: Value, link: &str) -> Value {
    if j["t"] == "term" { if let Some(t) = j["thread"].as_str().filter(|t| !far::is(t)).map(|t| far::id(link, t)) { j["thread"] = Value::String(t); } }
    j
}
/// What a request to another machine needs besides the router's checks (cheap to clone into a task).
struct Parts { sync: Arc<FarSync>, kept: Arc<Kept>, waiting: Arc<std::sync::Mutex<std::collections::HashMap<u64, usize>>>, watching: Watching, last_watch: LastWatch, pulling: Arc<std::sync::Mutex<std::collections::HashSet<u64>>> }
impl Router {
    fn parts(&self) -> Parts { Parts { sync: self.sync.clone(), kept: self.kept.clone(), waiting: self.waiting.clone(), watching: self.watching.clone(), last_watch: self.last_watch.clone(), pulling: self.pulling.clone() } }
    /// The machine a request goes to, or the error frames to answer at once; counts it as waiting (`Parts::run` gives it back).
    /// A person's message to a thread on one of the owner's machines, answering now or away: held here and answered at once (net/farsend.rs); the worker takes it
    /// there, where it cuts into the running turn, and the thread's queue strip shows it while it has not arrived. None for anything else.
    /// A person's post in a room there (`bots.post`) is held the same way, under the room: the owner logs it once by its id (`msg`), however often it is posted.
    async fn hold(&self, hub: &Arc<Hub>, id: &Value, m: &str, p: &Value) -> Option<Value> {
        // what is attached stays on this machine: refused here, or the message would arrive without it
        if m == "turn.start" && p["attachments"].as_array().is_some_and(|a| !a.is_empty()) && !far::params_link(p).is_empty() { return err(id, crate::files::attach::IMAGES_HERE).pop() }
        if !held_method(m) || self.copy { return None }
        let l = far::params_link(p); if l.is_empty() || !self.sync.mine(&l) { return None }
        let mut local = far::params_local(p, &l); if let Some(o) = local.as_object_mut() { o.remove("on"); }
        if local["msg"].as_str().map_or(true, str::is_empty) { local["msg"] = json!(format!("{}{}-{}", if m == "bots.post" { "p" } else { "m" }, farsend::now_ms(), hub.fresh_client())); }
        crate::session::composer::mention::bind_forward(&mut local, false);
        let key = if m == "bots.post" { "room" } else { "thread" };
        let th = p[key].as_str().unwrap_or("").to_string();
        let msg = local["msg"].as_str().unwrap_or("").to_string();
        // A mirror's durable outbox only holds IDs, even for base64 data/1 posts.
        if m == "bots.post" && !p["attachments"].is_null() {
            if crate::bots::api::room_link(hub, &th).await.is_none() { return err(id, "unknown room").pop() }
            let (home, room, list) = (hub.cfg.home.clone(), th.clone(), p["attachments"].clone());
            match tokio::task::spawn_blocking(move || crate::files::room_images::prepare(&home, &room, &list)).await {
                Ok(Ok(a)) if !a.is_empty() => local["attachments"] = Value::Array(a),
                Ok(Ok(_)) if !p["text"].as_str().unwrap_or("").trim().is_empty() => {},
                Ok(Err(why)) => return err(id, why).pop(),
                _ => return err(id, "empty or invalid post").pop(),
            }
        }
        if let Err(e) = self.out.hold_m(&th, &l, m, &msg, local, farsend::now_ms()) { return err(id, e).pop() }
        self.work(hub);
        Some(json!({"t":"reply","id":id,"ok":true,"result":{"held":true,"state":"queued"}}))
    }
    /// Typed text for a terminal of another machine: its place in the text is taken here, in the order asked. None for any other request.
    fn type_in(&self, hub: &Arc<Hub>, client: u64, id: &Value, m: &str, p: &Value) -> Option<Result<tokio::sync::oneshot::Receiver<Value>, Vec<Value>>> {
        let bytes = typed(m, p)?;
        let l = match self.reach(client, id, m, p) {
            Ok(l) => l,
            Err(e) => { let l = self.viewer_link(client, m, p); if !self.typing.under_way(client, &l, m, &far::params_local(p, &l)) { return Some(Err(e)) } l }
        };
        if self.kept.lost(client, &l, far::params_local(p, &l)["thread"].as_str().unwrap_or("")) { return Some(Err(err(id, kept::GONE))) }
        Some(Ok(self.typing.add(&self.sync, hub, client, &l, id.clone(), m, far::params_local(p, &l), bytes)))
    }
    fn plan(&self, client: u64, id: &Value, m: &str, p: &Value) -> Result<String, Vec<Value>> {
        let l = self.reach(client, id, m, p)?;
        { let mut w = self.waiting.lock().unwrap(); let n = w.entry(client).or_insert(0); if *n >= IN_FLIGHT { return Err(err(id, "too many requests to other machines are waiting")) } *n += 1; }
        Ok(l)
    }
    /// The machine a request goes to, when it may go there.
    fn reach(&self, client: u64, id: &Value, m: &str, p: &Value) -> Result<String, Vec<Value>> {
        let viewer = super::farview::is_viewer(m);
        let l = if viewer { self.viewer_link(client, m, p) } else { far::params_link(p) };
        if self.copy { return Err(err(id, "a hub on a copied log does not reach other machines")) }
        // (Far.rpc.pick: only the owner's own machines with sync on, and only what Fr.methods lets through; the viewers' reads are theirs)
        // (one of the owner's machines that is not listed as theirs right now: it is away or still starting, which is what the person is told)
        if !self.sync.own(&l) && self.sync.mine(&l) && (viewer || far::may(m)) { return Err(err(id, "that machine is away")) }
        if !self.sync.own(&l) || !(viewer || far::may(m)) { return Err(err(id, "that is done on its own machine")) }
        Ok(l)
    }
}
impl Parts {
    async fn run(&self, hub: &Arc<Hub>, client: u64, id: &Value, m: &str, p: &Value, l: &str) -> Value {
        let (sync, waiting, watching, last_watch, pulling) = (self.sync.clone(), self.waiting.clone(), self.watching.clone(), self.last_watch.clone(), self.pulling.clone());
        let viewer = super::farview::is_viewer(m);
        let mut local = far::params_local(p, l); if let Some(o) = local.as_object_mut() { o.remove("on"); }
        // Fast path for remote `git.diff`: short-TTL cache + binary `TAG_BLOB_RPC` (adaptive DEFLATE, zero double-escaping).
        if m == "git.diff" {
            let th = local["thread"].as_str().unwrap_or("");
            let raw = |k: &str, d: &str| match local.get(k) {
                Some(Value::String(x)) => x.clone(),
                Some(Value::Number(n)) => n.to_string(),
                _ => d.to_string(),
            };
            if let Some(res) = super::farfiles::fetch_git_diff(hub, l, th, &raw("from", "0"), &raw("to", "-1")).await {
                let frame = match res {
                    Ok(v) => far::reply_on(json!({"t":"reply","id":0,"ok":true,"result":v}), id, l),
                    Err(e) => err(id, &e).remove(0),
                };
                { let mut w = waiting.lock().unwrap(); if let Some(n) = w.get_mut(&client) { *n -= 1; if *n == 0 { w.remove(&client); } } }
                return frame;
            }
        }
        // a phone or window that is back takes its terminal over with a read: from here on what it prints is for this client
        let taking = viewer && m == "machine.term.read";
        let starting_watch = viewer
            && (taking || matches!(m, "term.open" | "machine.term.new" | "machine.term.signin")
                || ((m == "kicad.watch" || m == "kicad.watch.set")
                    && (p["sources"].as_array().map_or(false, |a| !a.is_empty())
                        || !p["kind"].as_str().unwrap_or("").is_empty())));
        let mut before = None;
        if starting_watch {
            // Register `watching` BEFORE sending `viewer.call` so frames pushed immediately over `/far/ws`
            // during `kicad.watch` / `term.open` are never dropped as stale before the RPC reply returns.
            let root = if m == "kicad.watch" || m == "kicad.watch.set" {
                p["root"].as_str().unwrap_or("").to_string()
            } else {
                watching.lock().unwrap().get(&client).filter(|(wl, _)| wl == l).map(|(_, r)| r.clone()).unwrap_or_default()
            };
            before = watching.lock().unwrap().insert(client, (l.to_string(), root));
            // (a read that is refused leaves the client with the machine it looked at)
            if let Some((old_link, _)) = before.as_ref().filter(|(old, _)| old != l && !taking) {
                spawn_drop(sync.clone(), hub.clone(), old_link.clone(), client);
            }
        }
        // A new thread there is named here, once for every time it is asked for (commands/plan.rs `create`): the owner that made it, lost the answer and
        // restarted finds it by that name. One that came with a name keeps it (the window's New thread, a phone's).
        if m == "thread.create" && ["clientKey", "creationKey"].iter().all(|k| local[*k].as_str().unwrap_or("").is_empty()) { local["clientKey"] = json!(hex::encode(super::pairing::urandom(16))); }
        let body = if viewer { json!({"id": 0, "m": "viewer.call", "p": {"sub": client, "m": m, "p": local}}).to_string() } else { json!({"id": 0, "m": m, "p": local}).to_string() };
        if m == "machine.term.read" { self.kept.left(l, local["thread"].as_str().unwrap_or("")).await }
        let body = nonced(&body);
        let (mut code, mut text) = post_numbered(&sync, hub, l, &body).await;
        if code == 200 && (m == "git.act" || m == "git.revert") {
            let th = local["thread"].as_str().unwrap_or("");
            if !th.is_empty() {
                super::farblob_cache::invalidate_thread(&hub.cfg.home, l, th);
                super::farfiles::invalidate_thread(l, th);
            }
        }
        // a new thread there whose request got no answer is asked once more, under the same number (a link that dropped a request is not a machine that
        // is away); over a second later, or the same bytes signed in the same second would be refused as a replay
        if code == 0 && m == "thread.create" { tokio::time::sleep(std::time::Duration::from_millis(1100)).await; (code, text) = post_numbered(&sync, hub, l, &body).await; }
        if viewer && (m == "kicad.watch" || m == "kicad.watch.set" || taking || matches!(m, "term.open" | "machine.term.new" | "machine.term.signin")) {
            let ok = code == 200 && serde_json::from_str::<Value>(&text).map_or(false, |v| v["ok"] == true);
            if ok && starting_watch {
                if m == "kicad.watch" || m == "kicad.watch.set" {
                    last_watch.lock().unwrap().insert(client, (l.to_string(), m.to_string(), local.clone()));
                }
                if let Some((old, _)) = before.filter(|(old, _)| taking && old != l) { spawn_drop(sync.clone(), hub.clone(), old, client) }
                if !super::peerws::open(&hub.cfg.home, l) && pulling.lock().unwrap().insert(client) { pull_loop(sync.clone(), hub.clone(), watching.clone(), pulling.clone(), client, l.to_string()); }
            } else if ok {
                watching.lock().unwrap().remove(&client);
                last_watch.lock().unwrap().remove(&client);
                spawn_drop(sync.clone(), hub.clone(), l.to_string(), client);
            } else if starting_watch {
                // Watch call failed: roll back pre-registered watch if still pointing at `l` (a read: unless another terminal there is this client's).
                let asked = local["thread"].as_str().unwrap_or("");
                let others = taking && self.kept.on(l, false).iter().any(|(c, k)| *c == client && k != asked);
                let mut w = watching.lock().unwrap();
                if !others && w.get(&client).is_some_and(|(wl, _)| wl == l) {
                    match before.filter(|_| taking) { Some(b) => { w.insert(client, b); } None => { w.remove(&client); } }
                }
            }
        }
        let mut frame = answered(&sync, m, id, l, code, &text);
        if code == 200 && frame["ok"] == true && matches!(m, "machine.term.new" | "machine.term.signin" | "machine.term.read") {
            let want = if m == "machine.term.read" {
                Some(local["thread"].as_str().unwrap_or("").to_string())
            } else if m == "machine.term.signin" {
                Some(crate::settings::accounts_there::key_of(local["provider"].as_str().unwrap_or("")))
            } else {
                None
            };
            frame = qualify_terminal(frame, id, l, want.as_deref());
        }
        if viewer && (code == 200 || m == "machine.term.stop") { self.kept.answered(client, l, m, &local, &frame) }
        { let mut w = waiting.lock().unwrap(); if let Some(n) = w.get_mut(&client) { *n -= 1; if *n == 0 { w.remove(&client); } } }
        frame
    }
}
/// The frame for a client of what that machine answered.
pub(super) fn answered(sync: &FarSync, m: &str, id: &Value, l: &str, code: u16, text: &str) -> Value {
    if code == 0 { return err(id, "that machine is away").remove(0) }
    if code != 200 { return err(id, &format!("that machine did not take it: {}", text.chars().take(120).collect::<String>())).remove(0) }
    let r = far::reply_on(serde_json::from_str::<Value>(text).unwrap_or_else(|_| json!({"t":"reply","ok":false,"error":"invalid reply from that machine","id":0})), id, l);
    if r["ok"] == true && matches!(m, "machine.term.new" | "machine.term.signin" | "machine.term.read") { return r }
    crate::settings::provider_notice::rewrite_remote_reply(r, &machine_name(sync, l))
}
/// The signed channel determines the destination. A read also has to name the exact
/// terminal requested before the caller may consume any of its screen bytes.
fn qualify_terminal(mut reply: Value, id: &Value, link: &str, expected: Option<&str>) -> Value {
    let key = reply["result"]["key"].as_str().unwrap_or("");
    if !crate::term::machine_term_key(key) || expected.is_some_and(|want| want != key) {
        return err(id, "The other machine returned an unexpected terminal").remove(0)
    }
    reply["result"]["key"] = json!(far::id(link, key));
    reply["result"]["on"] = json!(link);
    reply
}

#[test]
fn machine_terminal_identity_rejects_mismatched_and_old_replies() {
    let reply = json!({"ok":true,"result":{"key":"rterm:45","b":"YQ=="}});
    assert_eq!(qualify_terminal(reply.clone(), &json!(1), "p1", Some("rterm:45"))["result"],
               json!({"key":"p1~rterm:45","on":"p1","b":"YQ=="}));
    for frame in [json!({"ok":true}), json!({"ok":false,"error":"closed"}), json!({"id":null,"ok":false})] {
        assert_eq!(far::reply_on(frame, &json!(123), "p1")["id"], 123);
    }
    for bad in [reply, json!({"ok":true,"result":{"key":"s::1"}}), json!({"ok":true})] {
        let out = qualify_terminal(bad, &json!(1), "p1", Some("rterm:42"));
        assert_eq!(out["ok"], false);
        assert!(out["result"].is_null());
    }
}
impl FarRouter for Router {
    fn wants(&self, m: &str, p: &Value) -> bool {
        // files.tree answers here for a linked machine's project too: its rows are made from the listing that came over (net/farfiles.rs)
        if m.starts_with("editor.") || m == "files.tree" { return false }
        !far::params_link(p).is_empty()
    }
    fn wants_for(&self, client: u64, m: &str, p: &Value) -> bool {
        if super::farview::is_viewer(m) {
            let l = self.viewer_link(client, m, p);
            // a watch of a project of this machine: what the window held from another machine is let go immediately (and dropped remotely)
            if l.is_empty() && (m == "kicad.watch" || m == "kicad.watch.set") {
                let prev = self.watching.lock().unwrap().remove(&client);
                self.last_watch.lock().unwrap().remove(&client);
                if let (Some((old_link, _)), Some(hub)) = (prev, self.hub.get().and_then(|w| w.upgrade())) {
                    spawn_drop(self.sync.clone(), hub, old_link, client);
                }
            }
            return !l.is_empty()
        }
        self.wants(m, p)
    }
    fn announce<'a>(&'a self, hub: &'a Arc<Hub>, m: &'a str, p: &'a Value) -> Fut<'a, ()> {
        Box::pin(async move {
            if self.copy { return }
            let body = json!({"id": 0, "m": m, "p": p}).to_string();
            for (link, _, _) in machines_of(&self.sync) { let _ = post(&self.sync, hub, &link, &body).await; }
        })
    }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, client: u64, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        self.remember_hub(hub);
        Box::pin(async move {
            if let Some(r) = self.hold(hub, id, m, p).await { return vec![r] }
            if let Some(r) = self.type_in(hub, client, id, m, p) {
                let (hub, rx) = (hub.clone(), match r { Ok(rx) => rx, Err(e) => return e });
                tokio::spawn(async move { if let Ok(frame) = rx.await { hub.far_replied(client, &frame); hub.push(client, frame); } });
                return vec![]
            }
            let l = match self.plan(client, id, m, p) { Ok(l) => l, Err(e) => return e };
            // (Far.rpc.job): the request is out on a task of its own and the answer is pushed when it comes; this connection goes on meanwhile
            let (me, hub, id, m, p) = (self.parts(), hub.clone(), id.clone(), m.to_string(), p.clone());
            let watch = (m == "kicad.watch").then(|| crate::session::begin_watch(client)).flatten();
            tokio::spawn(async move { let frame = me.run(&hub, client, &id, &m, &p, &l).await;
                if frame["ok"] == true && crate::session::finish_watch(client, watch, &p) { hub.bump_views(); }
                hub.far_replied(client, &frame); /* (a Diff's or a folder's answer is the view's read: its next request carries it) */ hub.push(client, frame); });
            vec![]
        })
    }
    fn ask<'a>(&'a self, hub: &'a Arc<Hub>, client: u64, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Option<Value>> {
        self.remember_hub(hub);
        Box::pin(async move {
            if !self.wants_for(client, m, p) { return None }
            if let Some(r) = self.hold(hub, id, m, p).await { return Some(r) }
            if let Some(r) = self.type_in(hub, client, id, m, p) { return match r { Ok(rx) => rx.await.ok(), Err(mut e) => Some(e.remove(0)) } }
            let l = match self.plan(client, id, m, p) { Ok(l) => l, Err(mut e) => return Some(e.remove(0)) };
            Some(self.parts().run(hub, client, id, m, p, &l).await)
        })
    }
    fn mcp<'a>(&'a self, hub: &'a Arc<Hub>, link: &'a str, from: &'a str, tool: &'a str, args: &'a Value) -> Fut<'a, Result<(bool, Value), String>> {
        Box::pin(async move {
            if self.copy { return Err("a hub on a copied log does not reach other machines".into()) }
            if !self.sync.own(link) { if self.sync.mine(link) { return Err("that machine is away".into()) } return Err(format!("no machine of yours is linked as {link} (machine_list shows them)")) }
            // Enforce the second-machine consent decision (`bot.tools.<link>`) for remote bot/agent tools
            // (internal health probes `machine_list` and reply-back `launch_report` are exempt).
            if tool != "machine_list" && tool != "launch_report" && !crate::present::fleet::prompts::bot_tools_allowed(hub, link).await {
                let mname = machine_name(&self.sync, link);
                let home_name = crate::net::botnet::name().await;
                let prompt = crate::present::fleet::prompts::second_machine_prompt(
                    &crate::present::fleet::prompts::SecondMachineFacts {
                        bot_name: "Bub".into(),
                        home_name,
                        new_machine_mid: link.to_string(),
                        new_machine_name: mname.clone(),
                    },
                );
                if !from.is_empty() && hub.model().await.threads.contains_key(from) {
                    let now_ms = crate::hub::now_ms();
                    let at = now_ms / 1000;
                    let _ = hub.commit(&json!({
                        "$": "ActivityLogged",
                        "thread": from,
                        "act": format!("tr-{now_ms}"),
                        "tone": "warn",
                        "kind": "tools",
                        "summary": format!("Not run: this bot may not use tools on {mname} yet. Allow it in Settings, Machines."),
                        "at": at,
                    })).await;
                }
                return Ok((
                    false,
                    json!({
                        "reason_code": "bot.tools.not_allowed_on_machine",
                        "label_key": "bot.tools.not.allowed.on.machine",
                        "args": [{"k": "machine", "v": mname}],
                        "prompt": prompt,
                    }),
                ));
            }
            let body = json!({"id": 0, "m": "mcp.call", "p": {"tool": tool, "from": from, "args": args}}).to_string();
            let (code, text) = post(&self.sync, hub, link, &body).await;
            match code {
                c if unavailable(c) => Err("that machine is away".into()),
                // an older Backplane there answers but cannot run this yet (it predates mcp.call): it is not away, it needs the update
                501 => Err(format!("{OLDER}: {}", text.chars().take(160).collect::<String>())),
                200 => { let v: Value = serde_json::from_str(&text).map_err(|_| "invalid reply from that machine".to_string())?; Ok((v["ok"].as_bool().unwrap_or(false), v.get("body").cloned().unwrap_or(Value::Null))) }
                _ => Err(format!("that machine did not take it: {}", text.chars().take(160).collect::<String>())),
            }
        })
    }
    fn machines(&self) -> Vec<(String, String, String)> { machines_of(&self.sync) }
    fn raw_paired<'a>(&'a self, hub: &'a Arc<Hub>, link: &'a str, m: &'a str, p: &'a Value) -> Fut<'a, (u16, String)> {
        Box::pin(async move {
            if self.copy || !(self.sync.own(link) || self.sync.mine(link)) { return (0, String::new()) }
            post(&self.sync, hub, link, &json!({"id": 0, "m": m, "p": p}).to_string()).await
        })
    }
    fn raw<'a>(&'a self, hub: &'a Arc<Hub>, link: &'a str, m: &'a str, p: &'a Value) -> Fut<'a, (u16, String)> {
        Box::pin(async move {
            if self.copy || !self.sync.own(link) { return (0, String::new()) }
            post(&self.sync, hub, link, &json!({"id": 0, "m": m, "p": p}).to_string()).await
        })
    }
    fn is_watching(&self, client: u64, link: &str) -> bool {
        self.watching.lock().unwrap().get(&client).is_some_and(|(l, _)| l == link)
    }
    fn client_gone(&self, hub: &Arc<Hub>, client: u64) {
        let told = self.kept.client_gone(client);
        let prev = self.watching.lock().unwrap().remove(&client);
        self.last_watch.lock().unwrap().remove(&client);
        if let Some((old_link, _)) = prev {
            drop_then(self.sync.clone(), hub.clone(), old_link, client, told);
        }
    }
    fn on_peer_connected(&self, hub: &Arc<Hub>, link: &str) {
        if self.copy || !self.sync.own(link) {
            return;
        }
        let replay: Vec<(u64, String, Value)> = self
            .last_watch
            .lock()
            .unwrap()
            .iter()
            .filter(|(c, (l, _, _))| l == link && hub.is_attached(**c))
            .map(|(c, (_, m, p))| (*c, m.clone(), p.clone()))
            .collect();
        // (also those whose line was not seen to go: the other end may have seen it)
        let mine = self.kept.on(link, false);
        if !mine.is_empty() {
            let (at, hub, link) = (self.parts(), hub.clone(), link.to_string());
            tokio::spawn(async move { for (client, key) in mine { if !rejoin(&at, &hub, client, &link, &key).await { break } } });
        }
        let machine = machine_name(&self.sync, link);
        for (client, m, mut local) in replay {
            // Ensure `watching` holds `(client, link)` before replaying `last_watch` so incoming
            // `/far/ws` frames from the replayed watch are never dropped as stale after an offline rollback.
            let root = local["root"].as_str().unwrap_or("").to_string();
            self.watching.lock().unwrap().insert(client, (link.to_string(), root));
            if m == "kicad.watch" {
                if let Some(o) = local.as_object_mut() {
                    o.insert("fresh".into(), json!(true));
                }
            }
            hub.push(client, json!({"t": "plot", "offline": false, "link": link, "machine": machine}));
            let (sync, hub2, link2) = (self.sync.clone(), hub.clone(), link.to_string());
            tokio::spawn(async move {
                let body = json!({"id": 0, "m": "viewer.call", "p": {"sub": client, "m": m, "p": local}}).to_string();
                let _ = post(&sync, &hub2, &link2, &body).await;
            });
        }
    }
    fn on_peer_disconnected(&self, hub: &Arc<Hub>, link: &str) {
        if self.copy || !self.sync.own(link) {
            return;
        }
        let clients: Vec<u64> = self
            .watching
            .lock()
            .unwrap()
            .iter()
            .filter(|(c, (l, _))| l == link && hub.is_attached(**c))
            .map(|(c, _)| *c)
            .collect();
        for (client, key) in self.kept.on(link, true) {
            self.typing.lose(client, link, &key, kept::GONE);
            hub.push(client, kept::state_frame(link, &key, kept::gone_state(&hub.cfg.home, link)));
        }
        tokio::spawn(ask_lost(self.parts(), hub.clone(), link.to_string()));
        let machine = machine_name(&self.sync, link);
        for client in clients {
            hub.push(client, json!({"t": "plot", "offline": true, "link": link, "machine": machine}));
            if self.pulling.lock().unwrap().insert(client) {
                pull_loop(
                    self.sync.clone(),
                    hub.clone(),
                    self.watching.clone(),
                    self.pulling.clone(),
                    client,
                    link.to_string(),
                );
            }
        }
    }
}
/// The line to `link` has just gone: its terminals are asked for until that machine answers, one after the other, by one asker for all of them. Plain
/// HTTP may still work: it is tried every 5 s, and a machine that does not answer for one terminal is not asked for the others in that turn.
async fn ask_lost(at: Parts, hub: Arc<Hub>, link: String) {
    if !at.kept.ask(&link) { return }
    let sec = std::time::Duration::from_secs; tokio::time::sleep(sec(1)).await;
    while let Some(lost) = at.kept.next(&link) {
        let mut answers = true;
        for (client, key, over) in lost {
            if !hub.is_attached(client) { at.kept.closed(client, &link, &key) }
            else if over { at.kept.closed(client, &link, &key); hub.push(client, kept::state_frame(&link, &key, "stopped")); }
            // (it may have been found meanwhile)
            else if answers && at.kept.lost(client, &link, &key) { answers = rejoin(&at, &hub, client, &link, &key).await }
        }
        tokio::time::sleep(sec(5)).await;
    }
}
/// Ask for a window's terminal on `link` again: its screen is drawn anew and it goes on, or it is closed there. False: no answer.
async fn rejoin(at: &Parts, hub: &Arc<Hub>, client: u64, link: &str, key: &str) -> bool {
    let call = |m: &str| json!({"id": 0, "m": "viewer.call", "p": {"sub": client, "m": m, "p": {"thread": key}}}).to_string();
    let (code, text) = post(&at.sync, hub, link, &call("machine.term.read")).await;
    let r = if code == 200 { serde_json::from_str::<Value>(&text).unwrap_or(Value::Null) } else { Value::Null };
    if r["ok"] == false { at.kept.closed(client, link, key); hub.push(client, kept::state_frame(link, key, "stopped")); return true }
    if r["ok"] != true || r["result"]["key"] != json!(key) { return false }
    if !hub.is_attached(client) { spawn_drop(at.sync.clone(), hub.clone(), link.to_string(), client); return true }
    if at.kept.stop(client, link, key) {
        let done = post(&at.sync, hub, link, &call("machine.term.stop")).await.0 == 200;
        if done { at.kept.closed(client, link, key) }
        return done
    }
    at.kept.open(client, link, key);
    at.watching.lock().unwrap().entry(client).or_insert_with(|| (link.to_string(), String::new()));
    hub.push(client, kept::screen_frame(link, key, &r["result"]));
    if !super::peerws::open(&hub.cfg.home, link) && at.pulling.lock().unwrap().insert(client) { pull_loop(at.sync.clone(), hub.clone(), at.watching.clone(), at.pulling.clone(), client, link.to_string()); }
    true
}
/// The worker of the held messages: each thread's oldest goes to its machine (several machines at once), the owner's answer decides (farsend::outcome), and when
/// what the strip shows changes the views are told (the window asks again) and the phones get a `queue` push for the thread.
async fn send_held(sync: Arc<FarSync>, hub: std::sync::Weak<Hub>, out: Arc<Outbox>) {
    let mut shown = vec![];
    loop {
        let Some(h) = hub.upgrade() else { return };
        let now = farsend::now_ms();
        for trip in out.take_due(now) {
            let (sync, hub2, out2) = (sync.clone(), h.clone(), out.clone());
            tokio::spawn(async move {
                let item = &trip.item;
                if !super::threadmove::wanted(&hub2, item).await { out2.forget(&item.msg); return }
                let body = item.body().to_string();
                let images = if item.m == "bots.post" && item.p["attachments"].is_array() {
                    match crate::bots::api::of(&hub2) {
                        Some(b) => b.send_room_images(&item.link, &item.thread, &item.p["attachments"]).await,
                        None => Err((true, "bots unavailable".into())),
                    }
                } else { Ok(()) };
                let (code, text) = match images {
                    Ok(()) => post(&sync, &hub2, &item.link, &body).await,
                    Err((retry, why)) => (if retry { 503 } else { 400 }, why),
                };
                let text = if code == 200 {
                    serde_json::from_str::<Value>(&text)
                        .ok()
                        .filter(crate::settings::provider_notice::is_local_refusal_reply)
                        .map(|v| crate::settings::provider_notice::rewrite_remote_reply(v, &machine_name(&sync, &item.link)).to_string())
                        .unwrap_or(text)
                } else {
                    text
                };
                out2.answered(&item.msg, code, &text, farsend::now_ms());
            });
        }
        let now_shown = out.shown(farsend::now_ms());
        if now_shown != shown {
            let mut threads: Vec<String> = now_shown.iter().chain(shown.iter()).map(|x| x.0.clone()).collect(); threads.sort(); threads.dedup();
            for t in threads { let _ = h.frames.send(json!({"t":"queue","thread":t})); }
            h.bump_views(); shown = now_shown;
        }
        drop(h);
        tokio::select! { _ = out.kick.notified() => {}, _ = tokio::time::sleep(std::time::Duration::from_millis(250)) => {} }
    }
}
/// What `Router::hold` keeps until its machine takes it: a person's message to a thread there, and a person's post in a room there
pub fn held_method(m: &str) -> bool { m == "turn.start" || m == "bots.post" }
/// The owner's side: the ids of the messages a linked machine posted lately, so one it posts again (its answer was lost on the way) runs once.
static TAKEN: std::sync::Mutex<std::collections::VecDeque<String>> = std::sync::Mutex::new(std::collections::VecDeque::new());
fn taken_before(link: &str, msg: &str) -> bool { !msg.is_empty() && TAKEN.lock().unwrap().iter().any(|k| *k == format!("{link}/{msg}")) }
fn taken(link: &str, msg: &str) { if msg.is_empty() { return } let mut t = TAKEN.lock().unwrap(); t.push_back(format!("{link}/{msg}")); while t.len() > 512 { t.pop_front(); } }

/// The start of the error `mcp` gives when the machine answered 501: it is up, on a build that cannot take the request.
pub const OLDER: &str = "that machine runs an older Backplane: update it there";
/// The owner's own machines this hub is linked to: (link id, name, address)
pub fn machines_of(sync: &FarSync) -> Vec<(String, String, String)> {
    let j = sync.peering.routes.machines_value();
    let rows: Vec<(String, String, String)> = sync.peering.table.with(|p| p.live().into_iter().filter(|r| super::farsync::own_link(p, &j, &r.id)).map(|r| (r.id, r.name, r.url)).collect());
    // names are unique: two machines called the same are told apart (`bots::mesh::unique_labels`), so `~name` and `name@machine` mean one machine
    let names: Vec<(String, String)> = rows.iter().map(|r| (r.0.clone(), r.1.clone())).collect();
    let uniq = crate::bots::mesh::unique_labels(&names, crate::bots::mesh::RESERVED);
    rows.into_iter().zip(uniq).map(|(r, (_, label))| (r.0, label, r.2)).collect()
}

fn machine_name(sync: &FarSync, link: &str) -> String {
    machines_of(sync)
        .into_iter()
        .find(|(id, _, _)| id == link)
        .map(|(_, name, _)| name)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| link.to_string())
}

/// The bots lane's transport for `owner.mail` (a signed POST to a linked machine); only to one of the owner's own (the request carries mail text).
pub struct Link { pub sync: Arc<FarSync>, pub hub: std::sync::Weak<Hub>, pub copy: bool }
impl OwnerLink for Link {
    fn post<'a>(&'a self, link: &'a str, body: String) -> Fut<'a, Option<(u16, String)>> {
        Box::pin(async move {
            if self.copy { return None }
            let hub = self.hub.upgrade()?;
            if !self.sync.own(link) { return None }
            match post(&self.sync, &hub, link, &body).await { (0, _) => None, r => Some(r) }
        })
    }
    fn machines(&self) -> Vec<(String, String, String)> { machines_of(&self.sync) }
}

pub struct RpcRoutes(pub Arc<FarSync>);
impl HttpHandler for RpcRoutes {
    fn routes(&self) -> &'static [&'static str] { &["/far/rpc"] }
    fn own_auth(&self) -> bool { true }
    fn body_max(&self) -> usize { 256 << 10 }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, req: &'a crate::auth::Req) -> Fut<'a, HttpReply> {
        Box::pin(async move { if req.method != "POST" { return HttpReply::text("404 Not Found", "not found") } serve(&self.0, hub, &super::peerhttp::PeerRoutes::preq(req)).await })
    }
}
fn json_reply(v: &Value) -> HttpReply { HttpReply { status: "200 OK", ctype: "application/json".into(), extra: String::new(), body: v.to_string().into_bytes() } }
fn refused_not_allowed(error: &str) -> HttpReply {
    let body = json!({
        "ok": false,
        "code": crate::present::fleet::delivery::DeliveryFailCode::NotAllowed.as_str(),
        "error": error,
    })
    .to_string()
    .into_bytes();
    HttpReply { status: "403 Forbidden", ctype: "application/json".into(), extra: String::new(), body }
}

/// POST /far/rpc on the owning hub
pub async fn serve(sync: &Arc<FarSync>, hub: &Arc<Hub>, r: &PReq) -> HttpReply { serve_with(crate::copy::on(), sync, hub, r).await }
/// A hub on a copy of a log takes nothing here: `turn.start` would be a real agent in a real folder, on a copy that is not the person's machine to act for.
/// (Default-deny, stated: not left to the copy holding no peer secrets.)
pub async fn serve_with(copy: bool, sync: &Arc<FarSync>, hub: &Arc<Hub>, r: &PReq) -> HttpReply {
    if copy { return HttpReply::text("403 Forbidden", "a hub on a copied log does not take /far/rpc") }
    let link = match sync.peering.signed_in("far-rpc", r) { Ok(p) => p, Err(e) => return e };
    serve_authenticated(copy, sync, hub, &link, &r.body).await
}

/// Dispatch an already-authenticated `/far/rpc` payload (from HTTP `signed_in` or `/far/ws`).
pub(crate) async fn serve_authenticated(copy: bool, sync: &Arc<FarSync>, hub: &Arc<Hub>, link: &str, body: &[u8]) -> HttpReply {
    if copy { return HttpReply::text("403 Forbidden", "a hub on a copied log does not take /far/rpc") }
    let link = link.to_string();
    // a link says where it is now: taken for an approved link whether or not the machine finder lists it (it is how the finder comes to find it)
    if let Ok(o) = serde_json::from_slice::<Value>(body) { if o["m"] == "peer.address" { return super::mesh::address_received(sync, hub, &link, &o["p"]).await } }
    if !sync.own(&link) { return refused_not_allowed("threads are shared with the owner's own machines") }
    let Ok(o) = serde_json::from_slice::<Value>(body) else { return HttpReply::text("400 Bad Request", "not JSON") };
    sync.once.run(&link, &o, body, Box::pin(serve_own(sync, hub, link.clone(), &o))).await
}
/// What a request that needs the agents or the bots is told while this hub starts or ends: nothing was done, ask again. The sender takes it for a machine that is off.
fn not_ready() -> HttpReply { HttpReply { status: "503 Service Unavailable", ctype: "text/plain".into(), extra: NOT_READY.into(), body: b"not ready: this machine is starting or ending".to_vec() } }
#[cfg(test)] pub(super) fn not_ready_for_tests() -> HttpReply { not_ready() }
const NOT_READY: &str = "Retry-After: 2\r\n";
pub(super) fn is_not_ready(r: &HttpReply) -> bool { r.status.starts_with("503") && r.extra == NOT_READY }
/// The request `o` of the owner's own machine `link`, run here.
async fn serve_own(sync: &Arc<FarSync>, hub: &Arc<Hub>, link: String, o: &Value) -> HttpReply {
    let m = o["m"].as_str().unwrap_or("");
    if m == "owner.mail" {
        let Some(bots) = crate::bots::api::of(hub) else { return HttpReply::text("503 Service Unavailable", "bots are not running") };
        let (code, body) = bots.owner_received(&link, o).await;
        return HttpReply { status: status(code), ctype: "text/plain".into(), extra: String::new(), body: body.into_bytes() };
    }
    let p = o.get("p").cloned().unwrap_or(Value::Null);
    if m.starts_with("bots.") && FAR_BOTS.contains(&m) {
        let Some(bots) = crate::bots::api::of(hub) else { return HttpReply::text("503 Service Unavailable", "bots are not running") };
        let (code, body) = bots.far_received(&link, m, &p).await;
        return HttpReply { status: status(code), ctype: "text/plain".into(), extra: String::new(), body: body.into_bytes() };
    }
    // the viewers of a window of another machine (net/farview.rs): the drawing is made here, where the files are
    match m {
        "viewer.call" => return json_reply(&super::farview::call(hub, &link, &o["p"]).await),
        "viewer.pull" => return json_reply(&super::farview::pull(hub, &link, &o["p"]).await),
        "viewer.drop" => return json_reply(&super::farview::drop_sub(hub, &link, &o["p"]).await),
        // an agent here showed a drawing: the windows of the owner's other machines show it too (their thread is this one through the link)
        "viewer.show" => {
            let g = |k: &str| o["p"][k].as_str().unwrap_or("").to_string();
            if !g("thread").is_empty() && !g("kind").is_empty() { hub.push_all(&json!({"t":"view","thread": far::id(&link, &g("thread")),"path": g("path"),"kind": g("kind"),"asked": o["p"]["asked"] == true})); }
            return json_reply(&json!({"t":"reply","ok":true}))
        }
        // an agent there opened a link: the window here that shows its thread opens it (files/openlink.rs)
        "link.open" => return json_reply(&crate::files::openlink::far(hub, &link, &o["p"]).await),
        // a paired machine viewing a thread's browser here: newest JPEG frame + tabs metadata
        "browser.screen" => return json_reply(&crate::term::driver::far_screen(hub, &link, p["bot"].as_str().unwrap_or("")).await),
        // a paired machine's browser tabs changed: mirror under `browser.tabs.<link>~<bot>` so rail badges and tab strips stay live
        "browser.tabs" => {
            let bot = p["bot"].as_str().unwrap_or("");
            let tabs = p["tabs"].as_str().unwrap_or("");
            if !bot.is_empty() && !far::is(bot) && crate::term::teach::part_ok(bot, false) {
                let _ = hub.set_info(&format!("browser.tabs.{}", far::id(&link, bot)), tabs).await;
            }
            return json_reply(&json!({"t":"reply","ok":true}))
        }
        // a paired machine's browser drive state changed ("" / "takeover" / "teach"): mirror under `drive.<link>~<bot>` so who drives stays in sync
        "browser.drive" => {
            let bot = p["bot"].as_str().unwrap_or("");
            let drive = p["drive"].as_str().unwrap_or("");
            if !bot.is_empty() && !far::is(bot) && crate::term::teach::part_ok(bot, false) && matches!(drive, "" | "takeover" | "teach") {
                let _ = hub.set_info(&format!("drive.{}", far::id(&link, bot)), drive).await;
            }
            return json_reply(&json!({"t":"reply","ok":true}))
        }
        // a paired machine's browser started/completed a download: rewrite bot & id under `<link>~...` and notify local clients
        "browser.download" => return json_reply(&crate::term::driver::far_download_event(hub, &link, &p)),
        // fetch a kept remote browser download's bytes from the owning hub
        "browser.download.get" => return json_reply(&crate::term::driver::far_download_get(hub, p["id"].as_str().unwrap_or("")).await),
        _ => {}
    }
    if m == "bots.mesh_code" { return super::mesh::serve_code(sync, hub, &o.get("p").cloned().unwrap_or(Value::Null)).await }
    if m == "ring.front" { return json_reply(&crate::bots::front::serve(hub, &link, &p).await) }
    // (whether that machine is there may be asked at any time, and a thread moves without them; everything else of the home needs the bots)
    if m.starts_with("home.") && !matches!(m, "home.ping" | "home.ring" | "home.thread_adopt" | "home.thread_pull") || m == "bot.stage.delta" { if !hub.start_gate.passed().await { return not_ready() } }
    if m.starts_with("home.") || m == "bot.stage.delta" { return json_reply(&super::homemove::serve(hub, &link, m, &p).await) }
    // the owner's sync accounts (settings/accounts_sync.rs): only ever between the owner's own machines (checked above)
    if m == "accounts.sync" || m == "accounts.drop" { return json_reply(&crate::settings::accounts_sync::serve(hub, &link, m, &p).await) }
    // the owner's Enterprise session sync (net/enterprise_hub.rs): keeps headless Enterprise Cloud Hubs fresh when desktop signs in
    if m == "enterprise.sync" { return json_reply(&super::enterprise_hub::serve_sync(hub, &p).await) }
    // sign in there (settings/accounts_there.rs): this machine signed in to its agents from the client the owner is using
    if m == "signin.state" || m == "signin.act" { return json_reply(&crate::settings::accounts_there::serve(hub, &link, m, &p).await) }
    // fleet updates (update/fleet.rs): coordinated Backplane + provider CLI updates across the owner's machines
    if matches!(m, "fleet.node.info" | "fleet.node.update" | "fleet.node.status" | "fleet.node.cancel") { return json_reply(&crate::update::fleet::serve_peer(hub, m, &p).await) }
    // the project registry (net/registry.rs): kept on the home, from the owner's own machines only (checked above)
    if m == "registry.put" || m == "registry.get" { return json_reply(&super::registry::serve(hub, &link, m, &p).await) }
    if m == "uber.sync" { return json_reply(&crate::bots::ubsync::serve(hub, &p).await) }
    if m == "settings.sync" { return json_reply(&super::settings_sync::serve(hub, &p).await) }
    // the design mirrors' transport (remote KiCad, remote SolidCraft): a file staged in pieces (net/farblob.rs), "its files changed" (net/farwatch.rs)
    if m == "stage.has" || m == "stage.put" { return json_reply(&super::farblob::serve(hub, &link, m, &p).await) }
    if m == "design.watch" || m == "design.sig" { return json_reply(&super::farwatch::serve(hub, &link, m, &p).await) }
    if matches!(m, "kicad.manifest" | "kicad.blob" | "kicad.blobs" | "kicad.push" | "kicad.project" | "kicad.lock" | "kicad.unlock") { return json_reply(&crate::files::kicad::remote::serve(hub, &link, m, &p).await) }
    if matches!(m, "solidcraft.manifest" | "solidcraft.blob" | "solidcraft.blobs" | "solidcraft.push" | "solidcraft.project" | "solidcraft.lock" | "solidcraft.unlock") { return json_reply(&crate::solidcraft::remote::serve(hub, &link, m, &p).await) }
    if m == "mcp.call" {
        let tool = p["tool"].as_str().unwrap_or("");
        if !MCP_REMOTE.contains(&tool) { return refused_not_allowed("not something this machine shares") }
        let from = p["from"].as_str().unwrap_or("");
        if from.is_empty() || from.contains('~') { return HttpReply::text("400 Bad Request", "who is asking?") }
        if tool == "plane_read" {
            let Some(bots) = crate::bots::api::of(hub) else { return HttpReply::text("503 Service Unavailable", "bots are not running") };
            let (code, body) = bots.far_received(&link, &format!("tool.{tool}"), &p["args"]).await;
            return if code == 200 { json_reply(&json!({"ok": true, "body": serde_json::from_str::<Value>(&body).unwrap_or(Value::String(body))})) } else { HttpReply { status: status(code), ctype: "text/plain".into(), extra: String::new(), body: body.into_bytes() } };
        }
        let Some(srv) = hub.far_mcp() else { return HttpReply::text("503 Service Unavailable", "agents are not running") };
        let (ok, body) = srv.serve(&link, &super::far::id(&link, from), tool, &p["args"]).await;
        return json_reply(&json!({"ok": ok, "body": body}));
    }
    let Some(feed) = sync.feed.get() else { return HttpReply::text("503 Service Unavailable", "not ready") };
    if !feed.allowed(m, &p) { return refused_not_allowed("not something this machine shares") }
    // as a local client's request (Far.client), here and never onward: the reply frame is the answer
    let msg = if m == "turn.start" { p["msg"].as_str().unwrap_or("").to_string() } else { String::new() };
    if taken_before(&link, &msg) { return json_reply(&json!({"t":"reply","id":0,"ok":true})) }
    // (a person's message: the sender keeps it and sends it to the next hub here)
    if m == "turn.start" && hub.start_gate.ending() { return not_ready() }
    // (no part of this hub answers `m` yet: it would be "unknown", and a message would be taken by the hub itself, with nobody to start its turn)
    if hub.rpc_for(m).is_none() && !hub.start_gate.passed().await { return not_ready() }
    let mut c = Conn { local_view_socket: false, sent: vec![], client: hub.fresh_client(), gen: "far".into(), view_id: String::new(), target: Value::Null, cbor: false, lastrev: 0 };
    let t0 = std::time::Instant::now();
    let out = hub.request_here(&mut c, &json!({"id": 0, "m": m, "p": p})).await;
    if t0.elapsed() > std::time::Duration::from_secs(3) { eprintln!("far: {m} from {link} took {} ms here", t0.elapsed().as_millis()); }
    match out.into_iter().find(|v| v["t"] == "reply") { Some(v) => {
        // the agents were closed under it. Its number is noted on the disk (data/posted.rs): sent again to the next hub, it is not posted twice if it is in the log already
        if m == "turn.start" && v["ok"] != true && hub.start_gate.ending() && matches!(v["error"].as_str(), Some(crate::agents::NO_ACTOR | crate::agents::UNSURE)) { return not_ready() }
        if v["ok"] == true { taken(&link, &msg) } json_reply(&v) } None => HttpReply::text("500 Internal Server Error", "no answer") }
}
/// The bots lane's requests between machines: a room's members, a post in it
const FAR_BOTS: &[&str] = &["bots.room_sync", "bots.room_post", "bots.list", "bots.room_join", "bots.room_leave", "bots.hello",
    // a swarm across machines (bots/xswarm.rs)
    "bots.swarm_join", "bots.swarm_adopt", "bots.swarm_image", "bots.room_image_get", "bots.swarm_sync", "bots.swarm_post", "bots.swarm_state", "bots.swarm_act", "bots.swarm_tell"];
/// `Fm.names` the owner's machines may call here (Fm.remote)
const MCP_REMOTE: &[&str] = &["thread_send", "thread_wait_now", "thread_interrupt", "thread_update", "thread_list", "thread_launch", "machine_list", "thread_read", "thread_handoff", "plane_read", "launch_report", "thread_settle", "lock_acquire", "lock_release"];
fn status(code: u16) -> &'static str { match code { 200 => "200 OK", 400 => "400 Bad Request", 403 => "403 Forbidden", 409 => "409 Conflict", 503 => "503 Service Unavailable", _ => "500 Internal Server Error" } }
